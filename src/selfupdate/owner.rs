//! Who manages an installed `bp`: `bp self update` itself, or another tool that must update it.
//!
//! Detection is best effort. A binary no detector claims counts as [`InstallOwner::Standalone`].

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use serde::Deserialize;

/// The crates.io package name `cargo install` records `bp` under.
const CRATE_NAME: &str = "backpressure";

/// The source IDs cargo records for a package installed from crates.io, through the git index or
/// the sparse index.
const CRATES_IO_SOURCES: [&str; 2] = [
    "registry+https://github.com/rust-lang/crates.io-index",
    "sparse+https://index.crates.io/",
];

/// The install tracker cargo keeps in each install root.
const CRATES_TOML: &str = ".crates.toml";

/// Who manages the installed executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOwner {
    /// A standalone binary that `bp self update` replaces.
    Standalone,
    /// Another tool installed this `bp` and updates it.
    Managed(Manager),
}

impl InstallOwner {
    /// Who manages `executable` (a canonical path), as this build and machine see it.
    #[must_use]
    pub fn of(executable: &Path) -> Self {
        detect(
            executable,
            packager_message(),
            default_cargo_root().as_deref(),
        )
    }

    /// The manager, unless `bp self update` owns the executable.
    #[must_use]
    pub fn manager(&self) -> Option<&Manager> {
        match self {
            Self::Standalone => None,
            Self::Managed(manager) => Some(manager),
        }
    }
}

/// A tool that installed `bp` and updates it in place of `bp self update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Manager {
    /// `cargo install` (or `cargo binstall`), which records `bp` in `<root>/.crates.toml`.
    Cargo(CargoInstall),
    /// mise, which marks its install directories.
    Mise(MiseInstall),
    /// A packager that built `bp` with `BP_SELF_UPDATE_DISABLED_MESSAGE`: its update
    /// instructions, shown as written.
    Packager(&'static str),
}

impl Manager {
    /// How to update `bp` with this manager, as a clause to follow "bp at <path> is managed by
    /// <manager>, so ": for example "update it with `cargo install backpressure`". A packager's
    /// message is returned trimmed but otherwise as written. It never mentions `bp lang update`;
    /// callers add that.
    #[must_use]
    pub fn instruction(&self) -> String {
        match self {
            Self::Cargo(install) => install.instruction(),
            Self::Mise(install) => install.instruction(),
            Self::Packager(message) => message.trim().to_owned(),
        }
    }
}

impl fmt::Display for Manager {
    /// The manager's name for messages: "cargo", "mise", or "its packager".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cargo(_) => f.write_str("cargo"),
            Self::Mise(_) => f.write_str("mise"),
            Self::Packager(_) => f.write_str("its packager"),
        }
    }
}

/// A `bp` that `cargo install` recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CargoInstall {
    root: CargoRoot,
    source: CargoSource,
}

impl CargoInstall {
    /// A `bp` cargo installed into `root` from `source`.
    #[must_use]
    pub(crate) fn new(root: CargoRoot, source: CargoSource) -> Self {
        Self { root, source }
    }

    /// The install root `bp` is in.
    #[must_use]
    pub fn root(&self) -> &CargoRoot {
        &self.root
    }

    /// Where cargo installed `bp` from.
    #[must_use]
    pub fn source(&self) -> CargoSource {
        self.source
    }

    /// See [`Manager::instruction`].
    fn instruction(&self) -> String {
        match (self.source, &self.root) {
            (CargoSource::CratesIo, CargoRoot::Default) => {
                format!("update it with `cargo install {CRATE_NAME}`")
            }
            (CargoSource::CratesIo, CargoRoot::Custom(root)) => format!(
                "update it with `cargo install {CRATE_NAME} --root {}`",
                quoted(root)
            ),
            (CargoSource::Other, _) => {
                "update it by rerunning the `cargo install` command that installed it".to_owned()
            }
            (CargoSource::Unknown, _) => "update it with cargo the way you installed it (its \
                                          install records could not be read)"
                .to_owned(),
        }
    }
}

/// The install root cargo used for `bp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CargoRoot {
    /// The root `cargo install` uses without `--root`.
    Default,
    /// Another root, which `cargo install` needs `--root` to reach again.
    Custom(PathBuf),
}

/// Where cargo installed `bp` from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CargoSource {
    /// crates.io: `cargo install backpressure` updates it.
    CratesIo,
    /// A git repository, a local path, or another registry: rerun the original command.
    Other,
    /// `bp` is in a cargo root whose install records could not be read.
    Unknown,
}

/// A `bp` that mise installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiseInstall(Option<String>);

impl MiseInstall {
    /// A `bp` mise installed as `tool`, when its install marker names one.
    #[must_use]
    pub(crate) fn new(tool: Option<String>) -> Self {
        Self(tool)
    }

    /// The tool name mise knows `bp` by, when its install marker names one.
    #[must_use]
    pub fn tool(&self) -> Option<&str> {
        self.0.as_deref()
    }

    /// See [`Manager::instruction`].
    fn instruction(&self) -> String {
        match &self.0 {
            Some(tool) => format!("update it with `mise upgrade --global {tool}`"),
            None => {
                "update it with `mise upgrade --global` and the name mise knows it by".to_owned()
            }
        }
    }
}

/// The packager's message, when this build was made with `BP_SELF_UPDATE_DISABLED_MESSAGE`.
fn packager_message() -> Option<&'static str> {
    option_env!("BP_SELF_UPDATE_DISABLED_MESSAGE").filter(|message| !message.trim().is_empty())
}

/// The root `cargo install` uses without `--root`: `CARGO_INSTALL_ROOT`, else `CARGO_HOME`, else
/// `~/.cargo`, canonicalized when it exists.
///
/// Cargo's `install.root` config setting is not read. Missing it is harmless: a `bp` under that
/// root is reported as [`CargoRoot::Custom`], whose instruction passes `--root` explicitly and so
/// still updates the right install.
fn default_cargo_root() -> Option<PathBuf> {
    let root = non_empty_var("CARGO_INSTALL_ROOT")
        .or_else(|| non_empty_var("CARGO_HOME"))
        .or_else(|| std::env::home_dir().map(|home| home.join(".cargo")))?;
    Some(canonical(&root))
}

/// The environment variable `name`, unless it is unset or empty.
fn non_empty_var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Who manages `executable`, given this build's packager message and the default cargo root.
///
/// A packager's message wins, then mise, then cargo. Mise comes before cargo because mise's cargo
/// backend runs `cargo install --root` into its own install directory, so a `bp` mise manages can
/// also be listed in a `.crates.toml`.
pub(crate) fn detect(
    executable: &Path,
    packager: Option<&'static str>,
    default_cargo_root: Option<&Path>,
) -> InstallOwner {
    let manager = packager
        .map(Manager::Packager)
        .or_else(|| mise_install(executable).map(Manager::Mise))
        .or_else(|| cargo_install(executable, default_cargo_root).map(Manager::Cargo));
    manager.map_or(InstallOwner::Standalone, InstallOwner::Managed)
}

/// What reading an install record found.
enum Record {
    /// No file at the path.
    Absent,
    /// A file that could not be read.
    Unreadable,
    /// The file's contents.
    Read(String),
}

impl Record {
    /// Read the record at `path`.
    fn read(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(raw) => Self::Read(raw),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Self::Absent,
            Err(_) => Self::Unreadable,
        }
    }
}

/// A file mise writes beside the tools it installs, per
/// <https://mise.jdx.dev/dev-tools/self-updating-tools.html>.
#[derive(Debug, Clone, Copy)]
enum MiseMarker {
    /// `installs/<tool>/.mise.backend.toml`, above the `<version>/` directories.
    Backend,
    /// `.mise-install.toml`, in installs that use the identity layout.
    Install,
}

impl MiseMarker {
    /// Every marker, in the order a directory is checked for them.
    const ALL: [Self; 2] = [Self::Backend, Self::Install];

    /// The marker's file name.
    fn file_name(self) -> &'static str {
        match self {
            Self::Backend => ".mise.backend.toml",
            Self::Install => ".mise-install.toml",
        }
    }

    /// The key holding the tool name mise knows the install by.
    fn tool_key(self) -> &'static str {
        match self {
            Self::Backend => "short",
            Self::Install => "requested_as",
        }
    }

    /// The mise install this marker records in `dir`, if the marker is there. A marker whose tool
    /// name cannot be read still marks a mise install.
    fn install_in(self, dir: &Path) -> Option<MiseInstall> {
        let tool = match Record::read(&dir.join(self.file_name())) {
            Record::Absent => return None,
            Record::Unreadable => None,
            Record::Read(raw) => toml::from_str::<toml::Table>(&raw).ok().and_then(|table| {
                table
                    .get(self.tool_key())
                    .and_then(toml::Value::as_str)
                    .filter(|tool| !tool.trim().is_empty())
                    .map(str::to_owned)
            }),
        };
        Some(MiseInstall::new(tool))
    }
}

/// The mise install `executable` belongs to: mise's guidance for self-updating tools is to look
/// for its markers in the executable's parent directories, not its environment variables, which
/// child processes inherit.
fn mise_install(executable: &Path) -> Option<MiseInstall> {
    executable.ancestors().skip(1).find_map(|dir| {
        MiseMarker::ALL
            .into_iter()
            .find_map(|marker| marker.install_in(dir))
    })
}

/// Cargo's v1 install tracker, `<root>/.crates.toml`, which `cargo install` and `cargo binstall`
/// maintain.
#[derive(Debug, Deserialize)]
// ast-grep-ignore: rust-no-single-field-struct — mirrors the `[v1]` table of cargo's `.crates.toml`
struct CratesToml {
    /// Package IDs (`"<name> <version> (<source>)"`) and the binaries each installed.
    v1: BTreeMap<String, Vec<String>>,
}

impl CratesToml {
    /// Where cargo installed `binary` from, if this crate installed it.
    fn source_of(&self, binary: &OsStr) -> Option<CargoSource> {
        self.v1
            .iter()
            .find(|(id, binaries)| {
                id.split_whitespace().next() == Some(CRATE_NAME)
                    && binaries.iter().any(|name| OsStr::new(name) == binary)
            })
            .map(|(id, _)| package_source(id))
    }
}

/// Whether a package ID's source is crates.io.
fn package_source(id: &str) -> CargoSource {
    let source = id
        .rsplit_once('(')
        .and_then(|(_, rest)| rest.strip_suffix(')'));
    match source {
        Some(source) if CRATES_IO_SOURCES.contains(&source) => CargoSource::CratesIo,
        _ => CargoSource::Other,
    }
}

/// The cargo install `executable` belongs to: it is in `<root>/bin` and `<root>/.crates.toml`
/// lists it, or that file exists but cannot be read.
fn cargo_install(executable: &Path, default_root: Option<&Path>) -> Option<CargoInstall> {
    let binary = executable.file_name()?;
    let bin = executable.parent()?;
    if bin.file_name() != Some(OsStr::new("bin")) {
        return None;
    }
    let root = bin.parent()?;
    let source = match Record::read(&root.join(CRATES_TOML)) {
        Record::Absent => return None,
        Record::Unreadable => CargoSource::Unknown,
        Record::Read(raw) => match toml::from_str::<CratesToml>(&raw) {
            Ok(record) => record.source_of(binary)?,
            Err(_) => CargoSource::Unknown,
        },
    };
    let root = if default_root.is_some_and(|default| canonical(default) == root) {
        CargoRoot::Default
    } else {
        CargoRoot::Custom(root.to_path_buf())
    };
    Some(CargoInstall::new(root, source))
}

/// `path` canonicalized, or as given when it cannot be.
fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `path` for a shell command, in double quotes when it contains whitespace.
fn quoted(path: &Path) -> String {
    let path = path.display().to_string();
    if path.chars().any(char::is_whitespace) {
        format!("\"{path}\"")
    } else {
        path
    }
}

#[cfg(test)]
mod tests;
