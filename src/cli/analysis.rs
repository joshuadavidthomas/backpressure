//! Options shared by the commands that analyze a codebase: `report`, `duplicates`, `hotspots`,
//! and `diff`.

use std::collections::HashSet;
use std::num::NonZeroUsize;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::ArgAction;
use clap::Args;
use clap::ValueEnum;

use super::Failure;
use super::flag;
use crate::config::Config;
use crate::config::load_config;
use crate::dupes::DuplicationConfig;
use crate::dupes::TokenNormalization;
use crate::error::Error;
use crate::metrics::MetricKind;
use crate::render::OutputFormat;
use crate::render::SnippetMode;
use crate::walk::WalkOptions;

/// Discovery, filtering, and output options shared across analysis subcommands.
#[derive(Debug, Args)]
pub struct DiscoveryArgs {
    /// Path to a backpressure TOML config defining external languages.
    #[arg(long, value_name = "FILE")]
    config: Option<Utf8PathBuf>,

    /// Filter to specific language(s), e.g. --lang rust --lang contract.
    #[arg(long = "lang", value_name = "LANG", value_delimiter = ',')]
    languages: Vec<String>,

    /// Include or exclude files using ripgrep-style globs (prefix with `!` to exclude).
    #[arg(short = 'g', long = "glob", value_name = "GLOB")]
    globs: Vec<String>,

    /// Exclude files matching a glob pattern (shorthand for `--glob '!PATTERN'`).
    #[arg(long = "exclude", value_name = "GLOB")]
    excludes: Vec<String>,

    /// Number of threads used to analyze files (default: chosen from available CPU cores).
    #[arg(short = 'j', long, value_name = "N")]
    threads: Option<NonZeroUsize>,

    /// Output machine-readable JSON.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "json",
        value_parser = flag(OutputFormat::Json, OutputFormat::Text)
    )]
    json: OutputFormat,
}

/// How many rows a ranked table shows.
#[derive(Debug, Args)]
pub struct RowArgs {
    /// Number of rows to show (default: 10, or every row with --json).
    #[arg(long, value_name = "N")]
    top: Option<usize>,

    /// Show every row.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "all",
        conflicts_with = "top",
        value_parser = flag(RowScope::All, RowScope::Worst)
    )]
    all: RowScope,
}

/// Whether `--all` was passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowScope {
    Worst,
    All,
}

/// Rows a ranked table shows in text without `--top` or `--all`.
const DEFAULT_TOP: usize = 10;

impl RowArgs {
    /// Whether `--top` was passed.
    pub(super) const fn top_given(&self) -> bool {
        self.top.is_some()
    }

    /// Whether `--all` was passed.
    pub(super) const fn all_given(&self) -> bool {
        matches!(self.all, RowScope::All)
    }

    /// The most rows to show in `format`, or `None` for all of them.
    pub(super) const fn limit(&self, format: OutputFormat) -> Option<usize> {
        match (self.top, self.all, format) {
            (
                Some(top),
                RowScope::Worst | RowScope::All,
                OutputFormat::Text | OutputFormat::Json,
            ) => Some(top),
            (None, RowScope::Worst, OutputFormat::Text) => Some(DEFAULT_TOP),
            (None, RowScope::All, OutputFormat::Text)
            | (None, RowScope::Worst | RowScope::All, OutputFormat::Json) => None,
        }
    }
}

/// What counts as a duplicate and how each one is shown, shared by `bp duplicates` and `bp diff`.
#[derive(Debug, Args)]
pub struct DuplicationArgs {
    /// Smallest duplicate to report, in tokens (default: 35, or `[duplicates].min_tokens`).
    #[arg(long, value_name = "N")]
    min_tokens: Option<usize>,

    /// Smallest duplicate to report, in lines (default: 4, or `[duplicates].min_lines`).
    #[arg(long, value_name = "N")]
    min_lines: Option<usize>,

    /// Show the first 3 lines of each duplicated block under its cluster.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "snippet",
        value_parser = flag(SnippetMode::Preview, SnippetMode::Hidden)
    )]
    snippet: SnippetMode,

    /// Also match code containing a branch, loop, or other control flow whose copies differ only in identifier names or literal values (default: `[duplicates].normalized`).
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "normalized",
        value_parser = flag(NormalizationFlag::Normalized, NormalizationFlag::Inherit)
    )]
    normalized: NormalizationFlag,
}

/// Whether `--normalized` was explicitly passed on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NormalizationFlag {
    Inherit,
    Normalized,
}

impl DuplicationArgs {
    /// Duplicate detection settings: `config`'s, with any given here taking precedence.
    pub(super) fn duplication(&self, config: &Config) -> DuplicationConfig {
        let mut duplication = config.duplication();
        if let Some(min_tokens) = self.min_tokens {
            duplication = duplication.with_min_tokens(min_tokens);
        }
        if let Some(min_lines) = self.min_lines {
            duplication = duplication.with_min_lines(min_lines);
        }
        match self.normalized {
            NormalizationFlag::Inherit => duplication,
            NormalizationFlag::Normalized => {
                duplication.with_normalization(TokenNormalization::Normalized)
            }
        }
    }

    pub(super) const fn snippet(&self) -> SnippetMode {
        self.snippet
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(super) enum SortKey {
    /// Sonar-style control-flow complexity weighted by nesting depth.
    Cognitive,
    /// Decision points plus 1 (branches, loops, cases, catches, logical operators).
    Cyclomatic,
    /// Maximum control-flow nesting depth inside a function.
    Nesting,
    /// Distinct acyclic execution paths through a function (sequential branches multiply).
    Npath,
    /// Explicit return/throw/raise exits (minimum 1 per function).
    Exits,
    /// Total line span.
    Lines,
}

impl From<SortKey> for MetricKind {
    fn from(key: SortKey) -> Self {
        match key {
            SortKey::Cognitive => Self::Cognitive,
            SortKey::Cyclomatic => Self::Cyclomatic,
            SortKey::Nesting => Self::Nesting,
            SortKey::Npath => Self::NPath,
            SortKey::Exits => Self::Exits,
            SortKey::Lines => Self::Lines,
        }
    }
}

/// The PATHs given on the command line, or the current directory when there are none.
pub(super) fn resolve_paths(paths: &[Utf8PathBuf]) -> Vec<Utf8PathBuf> {
    if paths.is_empty() {
        vec![Utf8PathBuf::from(".")]
    } else {
        paths.to_vec()
    }
}

/// Load the config that applies to `paths`: the nearest `.bp.toml` above the first one, plus
/// `--config`.
pub(super) fn load_config_for(
    config_path: Option<&Utf8Path>,
    paths: &[Utf8PathBuf],
) -> Result<Config, Failure> {
    let search_start = paths
        .first()
        .map_or_else(|| Utf8Path::new("."), |p| p.as_path());
    Ok(load_config(search_start, config_path)?)
}

impl DiscoveryArgs {
    /// Optional explicit `--config` path.
    #[must_use]
    pub fn config_path(&self) -> Option<&Utf8Path> {
        self.config.as_deref()
    }

    /// Build file-discovery options from these flags and `config`'s excludes, validating `--lang` names.
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        let registry = config.registry();
        let mut selected = HashSet::new();
        for name in &self.languages {
            let Some(spec) = registry.resolve_cli_name(name) else {
                return Err(Error::UnknownLanguage {
                    name: name.clone(),
                    installed: registry
                        .iter()
                        .map(|spec| spec.slug().to_string())
                        .collect(),
                });
            };
            selected.insert(spec.slug().clone());
        }

        let mut globs = self.globs.clone();
        for exclude in &self.excludes {
            if exclude.starts_with('!') {
                globs.push(exclude.clone());
            } else {
                globs.push(format!("!{exclude}"));
            }
        }

        let options = WalkOptions::new(selected)
            .with_globs(globs)
            .with_excludes(config.excludes().to_vec())
            .with_duplication(config.duplication());
        Ok(match self.threads {
            Some(threads) => options.with_threads(threads),
            None => options,
        })
    }

    /// Requested output format (`--json` vs text).
    #[must_use]
    pub const fn output_format(&self) -> OutputFormat {
        self.json
    }
}
