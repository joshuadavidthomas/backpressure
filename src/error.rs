use camino::Utf8PathBuf;
use thiserror::Error;

/// Errors produced while loading configuration, grammars, or analyzing source files.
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

    #[error("git command `{command}` failed: {detail}")]
    GitCommand { command: String, detail: String },

    #[error("failed to run git: {0}")]
    GitIo(std::io::Error),

    #[error("failed to serialize JSON output: {0}")]
    Json(#[from] serde_json::Error),

    #[error("failed to write output: {0}")]
    Write(#[from] std::io::Error),
}
