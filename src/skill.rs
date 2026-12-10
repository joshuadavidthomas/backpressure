//! The companion agent skill, embedded in the binary so `bp skill install` always matches the
//! installed `bp`, and the coding-agent skill directories it installs into.

use std::fmt;
use std::io::ErrorKind;

use camino::Utf8Path;
use camino::Utf8PathBuf;

use crate::error::Error;

/// Directory name of the skill inside each agent's skills directory.
pub const SKILL_NAME: &str = "backpressure";

/// The skill's `SKILL.md`, from `skills/backpressure/SKILL.md` at build time.
pub const SKILL_MD: &str = include_str!("../skills/backpressure/SKILL.md");

const SKILL_FILE: &str = "SKILL.md";

/// A skills directory that coding agents read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillTarget {
    /// `~/.agents/skills`, read by most coding agents other than Claude Code.
    Agents,
    /// `$CLAUDE_CONFIG_DIR/skills` or `~/.claude/skills`, read by Claude Code.
    ClaudeCode,
}

impl fmt::Display for SkillTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Agents => "agents",
            Self::ClaudeCode => "claude-code",
        })
    }
}

/// Where the skill lives for one [`SkillTarget`], and whether that agent is on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillLocation {
    target: SkillTarget,
    dir: Utf8PathBuf,
    agent: AgentPresence,
}

/// Whether an agent's configuration directory exists, so the skill has somewhere to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPresence {
    Present,
    Absent,
}

/// What a [`SkillLocation`] holds compared with the embedded skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillState {
    /// The embedded skill is installed.
    Current,
    /// An older or edited `backpressure` skill is installed.
    Outdated,
    /// No skill is installed.
    Missing,
    /// The directory holds a different skill, which `bp` never overwrites or removes.
    Foreign,
    /// The agent is not on this machine.
    AgentAbsent,
}

impl fmt::Display for SkillState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Current => "installed",
            Self::Outdated => "outdated (run `bp skill install`)",
            Self::Missing => "not installed",
            Self::Foreign => "holds a different skill",
            Self::AgentAbsent => "agent not found",
        })
    }
}

impl SkillLocation {
    #[must_use]
    pub const fn target(&self) -> SkillTarget {
        self.target
    }

    /// The skill's directory, such as `~/.agents/skills/backpressure`.
    #[must_use]
    pub fn dir(&self) -> &Utf8Path {
        &self.dir
    }

    /// Compare what is installed here with the embedded skill.
    pub fn state(&self) -> Result<SkillState, Error> {
        if self.agent == AgentPresence::Absent {
            return Ok(SkillState::AgentAbsent);
        }
        let path = self.dir.join(SKILL_FILE);
        let installed = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(SkillState::Missing),
            Err(err) => return Err(Error::Fs { path, source: err }),
        };
        Ok(if installed == SKILL_MD {
            SkillState::Current
        } else if frontmatter_name(&installed) == Some(SKILL_NAME) {
            SkillState::Outdated
        } else {
            SkillState::Foreign
        })
    }

    /// Write the embedded skill here unless it is already current or the agent is absent.
    /// Returns the state before installing.
    pub fn install(&self) -> Result<SkillState, Error> {
        let state = self.state()?;
        match state {
            SkillState::Missing | SkillState::Outdated => {
                std::fs::create_dir_all(&self.dir).map_err(|err| Error::Fs {
                    path: self.dir.clone(),
                    source: err,
                })?;
                let path = self.dir.join(SKILL_FILE);
                std::fs::write(&path, SKILL_MD).map_err(|err| Error::Fs { path, source: err })?;
            }
            SkillState::Foreign => {
                return Err(Error::SkillConflict {
                    path: self.dir.clone(),
                });
            }
            SkillState::Current | SkillState::AgentAbsent => {}
        }
        Ok(state)
    }

    /// Remove the skill installed here. A symlinked skill directory, as `npx skills add` creates
    /// for Claude Code, is unlinked without touching its target. Returns the state before removing.
    pub fn remove(&self) -> Result<SkillState, Error> {
        let fs_err = |path: &Utf8Path| {
            let path = path.to_owned();
            move |source| Error::Fs { path, source }
        };
        if std::fs::symlink_metadata(&self.dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
            let state = self.state()?;
            if state == SkillState::Foreign {
                return Err(Error::SkillConflict {
                    path: self.dir.clone(),
                });
            }
            remove_symlink(&self.dir).map_err(fs_err(&self.dir))?;
            return Ok(state);
        }
        let state = self.state()?;
        match state {
            SkillState::Current | SkillState::Outdated => {
                let path = self.dir.join(SKILL_FILE);
                std::fs::remove_file(&path).map_err(fs_err(&path))?;
                // Keep the directory if the user added other files to it.
                match std::fs::remove_dir(&self.dir) {
                    Err(err) if err.kind() != ErrorKind::DirectoryNotEmpty => {
                        return Err(Error::Fs {
                            path: self.dir.clone(),
                            source: err,
                        });
                    }
                    Ok(()) | Err(_) => {}
                }
            }
            SkillState::Foreign => {
                return Err(Error::SkillConflict {
                    path: self.dir.clone(),
                });
            }
            SkillState::Missing | SkillState::AgentAbsent => {}
        }
        Ok(state)
    }
}

/// The skill locations on this machine: `~/.agents/skills` always, Claude Code's when its
/// configuration directory exists.
pub fn skill_locations() -> Result<Vec<SkillLocation>, Error> {
    let home = ["HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|var| std::env::var(var).ok().filter(|value| !value.is_empty()))
        .map(Utf8PathBuf::from)
        .ok_or(Error::HomeDirUnavailable)?;
    let claude_config = std::env::var("CLAUDE_CONFIG_DIR")
        .ok()
        .filter(|value| !value.is_empty())
        .map_or_else(|| home.join(".claude"), Utf8PathBuf::from);
    let claude_presence = if claude_config.is_dir() {
        AgentPresence::Present
    } else {
        AgentPresence::Absent
    };
    Ok(vec![
        SkillLocation {
            target: SkillTarget::Agents,
            dir: home.join(".agents").join("skills").join(SKILL_NAME),
            agent: AgentPresence::Present,
        },
        SkillLocation {
            target: SkillTarget::ClaudeCode,
            dir: claude_config.join("skills").join(SKILL_NAME),
            agent: claude_presence,
        },
    ])
}

fn frontmatter_name(skill_md: &str) -> Option<&str> {
    let mut lines = skill_md.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    lines
        .take_while(|line| line.trim_end() != "---")
        .find_map(|line| line.strip_prefix("name:"))
        .map(str::trim)
}

#[cfg(windows)]
fn remove_symlink(path: &Utf8Path) -> std::io::Result<()> {
    std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path))
}

#[cfg(not(windows))]
fn remove_symlink(path: &Utf8Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}
