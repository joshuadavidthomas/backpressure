use std::fmt;
use std::sync::Arc;

use camino::Utf8PathBuf;
use thiserror::Error;

use crate::fs::LockMode;
use crate::pack::PackName;

/// Reason why a language pack name failed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidPackNameReason {
    Empty,
    LeadingHyphen,
    InvalidCharacter,
    MissingDirName,
}

impl fmt::Display for InvalidPackNameReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("must not be empty"),
            Self::LeadingHyphen => f.write_str("must not start with `-`"),
            Self::InvalidCharacter => {
                f.write_str("must contain only ASCII letters, digits, `-`, or `_`")
            }
            Self::MissingDirName => f.write_str("could not derive a pack name from directory path"),
        }
    }
}

/// Reason why a `bp explain` target string failed to parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidExplainTargetReason {
    Empty,
    MissingLineNumber,
    ZeroLineNumber,
    InvalidLineNumber,
}

impl fmt::Display for InvalidExplainTargetReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("target must not be empty"),
            Self::MissingLineNumber => f.write_str("expected a 1-indexed line number after `:`"),
            Self::ZeroLineNumber => f.write_str("line numbers are 1-indexed (must be >= 1)"),
            Self::InvalidLineNumber => f.write_str("line number is out of range"),
        }
    }
}

/// Failure of a single target within a batch pack operation.
#[derive(Debug)]
pub struct BatchPackFailure {
    target: String,
    source: Error,
}

impl BatchPackFailure {
    #[must_use]
    pub const fn new(target: String, source: Error) -> Self {
        Self { target, source }
    }

    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    #[must_use]
    pub const fn source(&self) -> &Error {
        &self.source
    }
}

impl fmt::Display for BatchPackFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "  - {}: {}", self.target, self.source)
    }
}

fn format_batch_failures(failures: &[BatchPackFailure]) -> String {
    failures
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Errors produced while loading configuration, language packs, grammars, or analyzing files.
#[derive(Debug, Error)]
pub enum Error {
    #[error("failed to read {path}: {source}")]
    ReadFile {
        path: Utf8PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse config {path}: {source}")]
    ParseConfig {
        path: Utf8PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("language `{language}` in {config} must specify a `grammar` path")]
    MissingGrammar {
        language: String,
        config: Utf8PathBuf,
    },

    #[error("language `{language}` in {config} must specify a `query` path")]
    MissingQuery {
        language: String,
        config: Utf8PathBuf,
    },

    #[error("language `{language}` in {config} must specify at least one file extension")]
    MissingExtensions {
        language: String,
        config: Utf8PathBuf,
    },

    #[error("failed to load grammar library {path} for `{language}`: {source}")]
    LoadLibrary {
        language: String,
        path: Utf8PathBuf,
        #[source]
        source: libloading::Error,
    },

    #[error("failed to load symbol `{symbol}` from {path} for `{language}`: {source}")]
    LoadSymbol {
        language: String,
        symbol: String,
        path: Utf8PathBuf,
        #[source]
        source: libloading::Error,
    },

    #[error(
        "grammar `{language}` at {path} uses Tree-sitter ABI v{found}, but bp supports v{min}..=v{max}"
    )]
    UnsupportedAbi {
        language: String,
        path: Utf8PathBuf,
        found: usize,
        min: usize,
        max: usize,
    },

    #[error("invalid path glob override `{pattern}`: {source}")]
    InvalidOverride {
        pattern: String,
        #[source]
        source: ignore::Error,
    },

    #[error("invalid `exclude` pattern `{pattern}` in {config}: {source}")]
    InvalidExclude {
        pattern: String,
        config: Utf8PathBuf,
        #[source]
        source: ignore::Error,
    },

    #[error("failed to configure parser for `{language}`: {source}")]
    LanguageSetup {
        language: String,
        #[source]
        source: tree_sitter::LanguageError,
    },

    #[error("invalid tree-sitter query for `{language}`: {source}")]
    InvalidQuery {
        language: String,
        #[source]
        source: tree_sitter::QueryError,
    },

    #[error(
        "the `{language}` query uses unknown capture `@{capture}`; use a capture from backpressure's vocabulary, or start a helper capture's name with `_`"
    )]
    UnknownCapture { language: String, capture: String },

    #[error("failed to parse {path} as `{language}`")]
    ParseFailed { path: Utf8PathBuf, language: String },

    #[error("failed to set included parse range in {path} for `{language}`: {source}")]
    IncludedRange {
        path: Utf8PathBuf,
        language: String,
        #[source]
        source: tree_sitter::IncludedRangesError,
    },

    #[error("unknown language pack `{name}` (run `bp lang list --available` to see catalog packs)")]
    // ast-grep-ignore: rust-no-string-error-variant — raw CLI pack target or alias at external boundary
    UnknownPack { name: String },

    #[error(
        "could not fetch official pack `{name}` at `{pack_ref}`, the source this bp was built from ({detail}); if that commit was never pushed, install from a checkout with `bp lang add --path langs/{name}`"
    )]
    // ast-grep-ignore: rust-no-string-error-variant — raw CLI pack name at external boundary
    PackRefUnavailable {
        name: String,
        pack_ref: &'static str,
        detail: String,
    },

    #[error("`{name}` is not a pack name; to install from it, pass `{flag} {name}`")]
    PackNameIsSource { name: String, flag: &'static str },

    #[error("language pack `{name}` is not installed")]
    PackNotInstalled { name: PackName },

    #[error("unrecognized pack source `{value}`: expected `catalog:`, `path:`, or `git:`")]
    // ast-grep-ignore: rust-no-string-error-variant — raw receipt source string at deserialization boundary
    InvalidPackSource { value: String },

    #[error(
        "invalid language pack name `{name}` ({reason}): use ASCII letters, digits, `-`, or `_`"
    )]
    InvalidPackName {
        name: String,
        reason: InvalidPackNameReason,
    },

    #[error(
        "could not determine language packs directory (set BP_LANGS_DIR or XDG_DATA_HOME/HOME)"
    )]
    PackDirUnavailable,

    #[error("could not determine cache directory (set BP_CACHE_DIR or XDG_CACHE_HOME/HOME)")]
    CacheDirUnavailable,

    #[error("could not determine home directory for agent skills (set HOME)")]
    HomeDirUnavailable,

    #[error("{path} holds a different skill; move it aside to install the backpressure skill")]
    SkillConflict { path: Utf8PathBuf },

    #[error(
        "receipt {path} uses schema v{found}, but this version of bp only supports up to v{supported}; upgrade bp"
    )]
    UnsupportedReceiptSchema {
        path: Utf8PathBuf,
        found: u32,
        supported: u32,
    },

    #[error("failed to acquire {mode} lock for `{resource}` at {path}: {source}")]
    LockFailed {
        mode: LockMode,
        resource: String,
        path: Utf8PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error(
        "multiple pack operations failed:\n{}",
        format_batch_failures(failures)
    )]
    BatchPack { failures: Vec<BatchPackFailure> },

    #[error(
        "pack `{pack}` ({path}) uses pack format {found}, but this version of bp supports formats 1 to {supported}; upgrade bp"
    )]
    UnsupportedPackFormat {
        pack: PackName,
        path: Utf8PathBuf,
        found: u32,
        supported: u32,
    },

    #[error("pack `{pack}` manifest {path} is invalid: {detail}")]
    InvalidPackManifest {
        pack: String,
        path: Utf8PathBuf,
        detail: String,
    },

    #[error("no C compiler found (set CC, or install cc, clang, gcc, or zig)")]
    CompilerNotFound,

    #[error(
        "no C compiler builds for {arch}, which bp needs to load a grammar; found {found} (set CC to one that does)"
    )]
    CompilerWrongTarget { arch: &'static str, found: String },

    #[error("failed to launch C compiler `{compiler}` for `{language}`: {source}")]
    LaunchCompiler {
        language: String,
        compiler: String,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to compile Tree-sitter grammar for `{language}`: {detail}")]
    CompileGrammar { language: String, detail: String },

    #[error("failed to load language `{language}`: {source}")]
    LoadPackRuntime {
        language: String,
        #[source]
        source: Arc<Self>,
    },

    #[error("failed to serialize install receipt for pack `{pack}` at {path}: {source}")]
    SerializeReceipt {
        pack: String,
        path: Utf8PathBuf,
        #[source]
        source: toml::ser::Error,
    },

    #[error(
        "unknown language `{name}` ({})",
        unknown_language_hint(name, installed)
    )]
    UnknownLanguage {
        name: String,
        installed: Vec<String>,
    },

    #[error("path is not valid UTF-8: {}", path.display())]
    NonUtf8Path { path: std::path::PathBuf },

    #[error("filesystem error at {path}: {source}")]
    Fs {
        path: Utf8PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("git command `{command}` failed: {detail}")]
    GitCommand { command: String, detail: String },

    #[error("failed to run git: {0}")]
    GitIo(std::io::Error),

    #[error("failed to start {threads} worker threads: {source}")]
    ThreadPool {
        threads: usize,
        #[source]
        source: rayon::ThreadPoolBuildError,
    },

    #[error("`{option}` needs `{needs}`")]
    OptionNeedsUnit {
        option: &'static str,
        needs: &'static str,
    },

    #[error("invalid explain target `{target}`: {reason}")]
    InvalidExplainTarget {
        target: String,
        reason: InvalidExplainTargetReason,
    },

    #[error("unsupported file {path} ({})", unsupported_explain_hint(pack_hint.as_deref()))]
    UnsupportedExplainFile {
        path: Utf8PathBuf,
        pack_hint: Option<String>,
    },

    #[error("no function spans line {line} in {path}")]
    NoFunctionAtLine { path: Utf8PathBuf, line: usize },

    #[error(
        "no function matching {} found in {path}",
        format_function_names(names)
    )]
    FunctionNotFound {
        path: Utf8PathBuf,
        names: Vec<String>,
    },

    #[error("invalid object size `{size}` in `git cat-file --batch` header: {source}")]
    GitBatchObjectSize {
        size: String,
        #[source]
        source: std::num::ParseIntError,
    },

    #[error(transparent)]
    SelfUpdate(#[from] crate::selfupdate::SelfUpdateError),

    #[error("failed to serialize JSON output: {0}")]
    Json(#[from] serde_json::Error),

    #[error("failed to write output: {0}")]
    Write(#[from] std::io::Error),
}

impl Error {
    /// Whether output failed because the reader closed the pipe, as `bp report --json | head` does.
    #[must_use]
    pub fn is_broken_pipe(&self) -> bool {
        let kind = if let Self::Write(err) = self {
            Some(err.kind())
        } else if let Self::Json(err) = self {
            err.io_error_kind()
        } else {
            None
        };
        kind == Some(std::io::ErrorKind::BrokenPipe)
    }
}

fn unsupported_explain_hint(pack_hint: Option<&str>) -> String {
    match pack_hint {
        Some(pack) => format!(
            "no pack installed for this file — run `bp lang add {pack}`, or pass `--lang <LANG>`"
        ),
        None => String::from("no registered language matches its extension; pass `--lang <LANG>`"),
    }
}

fn format_function_names(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn unknown_language_hint(name: &str, installed: &[String]) -> String {
    if installed.is_empty() {
        format!("no language packs installed — run `bp lang add {name}`")
    } else {
        format!(
            "installed: {}; try `bp lang add {name}`",
            installed.join(", ")
        )
    }
}
