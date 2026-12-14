//! Options shared by the commands that analyze a codebase: `report`, `diff`, and `hotspots`.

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
use crate::dupes::TokenNormalization;
use crate::error::Error;
use crate::metrics::MetricKind;
use crate::report::ColorPreference;
use crate::report::OutputFormat;
use crate::report::RenderOptions;
use crate::report::SnippetMode;
use crate::report::ViewMode;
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

/// Discovery, filtering, and output options shared by `bp report` and `bp diff`.
#[derive(Debug, Args)]
pub struct AnalysisArgs {
    #[command(flatten)]
    discovery: DiscoveryArgs,

    /// Sort key for table rows.
    #[arg(long, value_enum, default_value_t = SortKey::Cognitive)]
    sort: SortKey,

    /// Limit number of table rows shown.
    #[arg(long, value_name = "N")]
    top: Option<usize>,

    /// Minimum token count for duplicate detection (default: 35, or `[duplicates].min_tokens`).
    #[arg(long, value_name = "N")]
    min_tokens: Option<usize>,

    /// Minimum line span for duplicate detection (default: 4, or `[duplicates].min_lines`).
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

/// What `--min-lines` limits: the line span of duplicate blocks, or the length of functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MinLinesTarget {
    Duplication,
    MetricFilter,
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

impl AnalysisArgs {
    /// Optional explicit `--config` path.
    #[must_use]
    pub fn config_path(&self) -> Option<&Utf8Path> {
        self.discovery.config_path()
    }

    /// Build file-discovery options from these flags and `config`'s excludes, validating `--lang` names.
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        self.walk_options_for(config, MinLinesTarget::Duplication)
    }

    pub(super) fn walk_options_for(
        &self,
        config: &Config,
        min_lines_target: MinLinesTarget,
    ) -> Result<WalkOptions, Error> {
        let mut duplication = config.duplication();
        if let Some(min_tokens) = self.min_tokens {
            duplication = duplication.with_min_tokens(min_tokens);
        }
        if min_lines_target == MinLinesTarget::Duplication
            && let Some(min_lines) = self.min_lines
        {
            duplication = duplication.with_min_lines(min_lines);
        }
        match self.normalized {
            NormalizationFlag::Inherit => {}
            NormalizationFlag::Normalized => {
                duplication = duplication.with_normalization(TokenNormalization::Normalized);
            }
        }

        Ok(self
            .discovery
            .walk_options(config)?
            .with_duplication(duplication))
    }

    /// `--min-lines`, if given.
    pub(super) const fn min_lines(&self) -> Option<usize> {
        self.min_lines
    }

    /// Requested output format (`--json` vs text).
    #[must_use]
    pub const fn output_format(&self) -> OutputFormat {
        self.discovery.output_format()
    }

    /// Build output rendering options for `view`.
    #[must_use]
    pub fn render_options(&self, view: ViewMode, color: ColorPreference) -> RenderOptions {
        RenderOptions::new(
            view,
            self.discovery.output_format(),
            self.sort.into(),
            self.top,
        )
        .with_color(color)
        .with_snippet(self.snippet)
    }
}
