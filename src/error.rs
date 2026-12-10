use std::sync::Arc;

use camino::Utf8PathBuf;
use thiserror::Error;

use crate::fs::LockMode;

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

    #[error("invalid test file glob `{pattern}` for `{language}`: {source}")]
    InvalidGlob {
        language: String,
        pattern: String,
        #[source]
        source: globset::Error,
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

    #[error("failed to parse {path} as `{language}`")]
    ParseFailed { path: Utf8PathBuf, language: String },

    #[error("unknown language pack `{name}` (run `bp lang list --available` to see catalog packs)")]
    UnknownPack { name: String },

    #[error("language pack `{name}` is not installed")]
    PackNotInstalled { name: String },

    #[error("unrecognized pack source `{value}`: expected `catalog:`, `path:`, or `git:`")]
    InvalidPackSource { value: String },

    #[error("invalid language pack name `{name}`: use ASCII letters, digits, `-`, or `_`")]
    InvalidPackName { name: String },

    #[error(
        "could not determine language packs directory (set BP_LANGS_DIR or XDG_DATA_HOME/HOME)"
    )]
    PackDirUnavailable,

    #[error("could not determine cache directory (set BP_CACHE_DIR or XDG_CACHE_HOME/HOME)")]
    CacheDirUnavailable,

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

    #[error("multiple pack operations failed:\n{details}")]
    BatchPack { details: String },

    #[error("pack `{pack}` manifest {path} is invalid: {detail}")]
    InvalidPackManifest {
        pack: String,
        path: Utf8PathBuf,
        detail: String,
    },

    #[error("no C compiler found (set CC or install cc/clang/gcc)")]
    CompilerNotFound,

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

    #[error("failed to serialize JSON output: {0}")]
    Json(#[from] serde_json::Error),

    #[error("failed to write output: {0}")]
    Write(#[from] std::io::Error),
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
