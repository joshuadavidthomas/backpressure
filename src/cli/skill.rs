//! `bp skill`: manage the companion agent skill embedded in `bp`.

use std::io::Write;

use clap::Subcommand;
use tabwriter::TabWriter;

use super::Failure;
use crate::skill::SKILL_MD;
use crate::skill::SkillState;
use crate::skill::skill_locations;

/// `bp skill` subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum SkillCommand {
    /// Install or update the skill for Claude Code and for agents that read `~/.agents/skills`.
    Install,
    /// Print the embedded `SKILL.md`.
    Show,
    /// Show where the skill is installed and whether it matches this `bp`.
    Status,
    /// Remove the skill from every location `bp skill install` writes to.
    Remove,
}

impl SkillCommand {
    pub(super) fn run<W: Write>(self, writer: &mut W) -> Result<(), Failure> {
        if self == Self::Show {
            write!(writer, "{SKILL_MD}")?;
            return Ok(());
        }
        let mut locations = skill_locations()?;
        if self == Self::Remove {
            // `npx skills add` links Claude Code's skill to `~/.agents/skills`; unlink it first.
            locations.reverse();
        }
        let mut table = TabWriter::new(&mut *writer).padding(2);
        for location in locations {
            let state = match self {
                Self::Install => location.install()?,
                Self::Remove => location.remove()?,
                Self::Status | Self::Show => location.state()?,
            };
            let line = match (self, state) {
                (_, SkillState::AgentAbsent) => format!("skipped ({state})"),
                (Self::Install, SkillState::Current) => "already up to date".to_owned(),
                (Self::Install, SkillState::Missing) => "installed".to_owned(),
                (Self::Install, SkillState::Outdated) => "updated".to_owned(),
                (Self::Remove, SkillState::Current | SkillState::Outdated) => "removed".to_owned(),
                (Self::Remove, SkillState::Missing) => "not installed".to_owned(),
                (Self::Install | Self::Remove | Self::Status | Self::Show, _) => state.to_string(),
            };
            writeln!(table, "{}\t{line}\t{}", location.target(), location.dir())?;
        }
        Ok(table.flush()?)
    }
}
