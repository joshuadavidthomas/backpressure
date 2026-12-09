use std::collections::HashSet;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::ArgAction;
use clap::Parser;
use clap::ValueEnum;

use crate::lang::LanguageRegistry;
use crate::metrics::MetricKind;
use crate::metrics::TestInclusion;
use crate::report::ColorPreference;
use crate::report::OutputFormat;
use crate::report::RenderOptions;
use crate::report::ViewMode;
use crate::walk::WalkOptions;

/// Top-level command mode requested by the CLI flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandMode {
    Analyze,
    Diff(String),
    ListLanguages,
}

/// Anti-slop code quality backpressure for coding agents.
#[derive(Debug, Parser)]
#[command(name = "bp", version, about)]
pub struct Cli {
    /// Files or directories to analyze (defaults to current directory).
    #[arg(value_name = "PATH")]
    paths: Vec<Utf8PathBuf>,

    /// Path to a backpressure TOML config defining external languages.
    #[arg(long, value_name = "FILE")]
    config: Option<Utf8PathBuf>,

    /// List all active built-in and configured plugin languages and exit.
    #[arg(long, action = ArgAction::Count)]
    list_languages: u8,

    /// Compare working tree against a git ref (default: HEAD), showing per-function deltas.
    #[arg(
        long,
        value_name = "REF",
        num_args = 0..=1,
        default_missing_value = "HEAD",
        conflicts_with_all = ["files", "functions", "list_languages"]
    )]
    diff: Option<String>,

    /// Show per-file complexity summary.
    #[arg(long, action = ArgAction::Count, conflicts_with = "functions")]
    files: u8,

    /// Show per-function complexity details.
    #[arg(long, action = ArgAction::Count, conflicts_with = "files")]
    functions: u8,

    /// Sort key for --files, --functions, and --diff views.
    #[arg(long, value_enum, default_value_t = SortKey::Cognitive)]
    sort: SortKey,

    /// Limit number of rows shown in --files, --functions, and --diff views.
    #[arg(long, value_name = "N")]
    top: Option<usize>,

    /// Filter to specific language(s), e.g. --lang rust --lang contract.
    #[arg(long = "lang", value_name = "LANG", value_delimiter = ',')]
    languages: Vec<String>,

    /// Include or exclude files using ripgrep-style globs (prefix with `!` to exclude).
    #[arg(short = 'g', long = "glob", value_name = "GLOB")]
    globs: Vec<String>,

    /// Exclude files matching a glob pattern (shorthand for `--glob '!PATTERN'`).
    #[arg(long = "exclude", value_name = "GLOB")]
    excludes: Vec<String>,

    /// Include test functions in complexity calculations.
    #[arg(long, action = ArgAction::Count)]
    include_tests: u8,

    /// Control ANSI color output.
    #[arg(long, value_enum, default_value_t = ColorArg::Auto)]
    color: ColorArg,

    /// Output machine-readable JSON.
    #[arg(long, action = ArgAction::Count)]
    json: u8,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SortKey {
    Cognitive,
    Cyclomatic,
    Nesting,
    Npath,
    Exits,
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

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ColorArg {
    Auto,
    Always,
    Never,
}

impl From<ColorArg> for ColorPreference {
    fn from(arg: ColorArg) -> Self {
        match arg {
            ColorArg::Auto => Self::Auto,
            ColorArg::Always => Self::Always,
            ColorArg::Never => Self::Never,
        }
    }
}

impl Cli {
    /// Whether the user requested `--list-languages`, `--diff`, or standard analysis.
    #[must_use]
    pub fn command_mode(&self) -> CommandMode {
        if self.list_languages > 0 {
            CommandMode::ListLanguages
        } else if let Some(base_ref) = &self.diff {
            CommandMode::Diff(base_ref.clone())
        } else {
            CommandMode::Analyze
        }
    }

    /// Optional explicit `--config` path.
    #[must_use]
    pub fn config_path(&self) -> Option<&Utf8Path> {
        self.config.as_deref()
    }

    /// Requested color preference.
    #[must_use]
    pub fn color_preference(&self) -> ColorPreference {
        self.color.into()
    }

    /// Target paths to scan (defaults to `.`).
    #[must_use]
    pub fn resolved_paths(&self) -> Vec<Utf8PathBuf> {
        if self.paths.is_empty() {
            vec![Utf8PathBuf::from(".")]
        } else {
            self.paths.clone()
        }
    }

    /// Build file-discovery options, validating `--lang` names against `registry`.
    pub fn walk_options(&self, registry: &LanguageRegistry) -> Result<WalkOptions, String> {
        let mut selected = HashSet::new();
        for name in &self.languages {
            let Some(spec) = registry.resolve_cli_name(name) else {
                let supported = registry
                    .iter()
                    .map(crate::lang::LanguageSpec::slug)
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "unknown language `{name}` (supported: {supported})"
                ));
            };
            selected.insert(spec.slug().to_owned());
        }

        let tests = if self.include_tests > 0 {
            TestInclusion::Include
        } else {
            TestInclusion::Exclude
        };

        let mut globs = self.globs.clone();
        for exclude in &self.excludes {
            if exclude.starts_with('!') {
                globs.push(exclude.clone());
            } else {
                globs.push(format!("!{exclude}"));
            }
        }

        Ok(WalkOptions::new(selected, tests).with_globs(globs))
    }

    /// Build output rendering options.
    #[must_use]
    pub fn render_options(&self) -> RenderOptions {
        let view = if self.functions > 0 {
            ViewMode::Functions
        } else if self.files > 0 {
            ViewMode::Files
        } else {
            ViewMode::Overview
        };

        let format = if self.json > 0 {
            OutputFormat::Json
        } else {
            OutputFormat::Text
        };

        let tests = if self.include_tests > 0 {
            TestInclusion::Include
        } else {
            TestInclusion::Exclude
        };

        RenderOptions::new(view, format, self.sort.into(), self.top, tests)
            .with_color(self.color.into())
    }
}
