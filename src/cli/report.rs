//! `bp report`.

use std::io::Write;
use std::num::NonZeroUsize;

use camino::Utf8PathBuf;
use clap::Args;
use clap::ValueEnum;

use super::Failure;
use super::analysis::DiscoveryArgs;
use super::analysis::RowArgs;
use super::analysis::SortKey;
use super::analysis::load_config_for;
use super::analysis::resolve_paths;
use crate::config::Config;
use crate::error::Error;
use crate::render;
use crate::render::ColorPreference;
use crate::render::MetricFilters;
use crate::render::OutputFormat;
use crate::render::RenderOptions;
use crate::render::ViewMode;
use crate::walk::WalkOptions;
use crate::walk::analyze_paths;

pub(super) const AFTER_LONG_HELP: &str = "\
Output:
  Without --by, totals: file, function, and line counts per language, with each language's average and maximum cognitive complexity and duplication share; then for each metric its total, average, median (p50), 95th percentile (p95), maximum, and worst function; `lines` there is function length. Nesting has no total and NPath has neither total nor average, shown as `-`: a sum of depths means nothing, and NPath values span so many orders of magnitude that the largest one decides both.
  --by dir       Total and maximum cognitive and cyclomatic complexity, maximum nesting, duplicated lines and their share, and file, function, and line counts. Files are grouped by their first --depth path components; top-level files are under `.`.
  --by file      The highest value of each metric among the file's functions, plus function and line counts. --sort lines ranks by the file's own length.
  --by function  Every metric and the function's `file:line`, ready for `bp explain`.
  --by range     How many functions, and what share of them, fall in each of five ranges of each metric: how much is complex, not where it is.
  When rows are left out, a last line says how many there are. --json has every row unless --top is given.
  --json always includes the totals in `overview` and `complexity`, plus the rows of --by in `dirs`, `files`, `functions`, or `ranges`.

Missing language packs:
  Files whose official language pack is not installed cannot be analyzed. The output counts them per language and gives the `bp lang add` command to run: in place of the report when no file could be analyzed, otherwise in a `Skipped` line after it. --json lists them in `uninstalled_packs`, left out when empty. None are counted when --lang is given. The exit status stays 0.

PATHs default to the current directory. bp respects `.gitignore`, skips hidden directories, and skips `exclude` patterns from `.bp.toml` except for paths named on the command line.

Examples:
  bp report
  bp report --by function
  bp report --by function --sort nesting src
  bp report --by function --min-nesting 4 --all
  bp report --by range --min-lines 30
  bp report --by file --lang rust
  bp report --by dir --depth 1
  bp report -g 'src/**' --exclude 'src/generated/**'";

/// Arguments for `bp report`.
#[derive(Debug, Args)]
#[command(
    mut_arg("top", |arg| arg.requires("by")),
    mut_arg("all", |arg| arg.requires("by")),
)]
pub struct ReportArgs {
    /// Files or directories to analyze (defaults to current directory).
    #[arg(value_name = "PATH")]
    paths: Vec<Utf8PathBuf>,

    /// List the worst directories, files, or functions, or count the functions in each range of each metric, instead of the totals.
    #[arg(long, value_enum, value_name = "UNIT")]
    by: Option<ReportUnit>,

    /// Metric that ranks directories, files, or functions, highest first (default: cognitive).
    #[arg(long, value_enum, value_name = "METRIC", requires = "by")]
    sort: Option<SortKey>,

    #[command(flatten)]
    rows: RowArgs,

    /// Only include functions, or files with a function, of cognitive complexity >= N. Several `--min-*` options must all hold for the same function.
    #[arg(long, value_name = "N", requires = "by")]
    min_cognitive: Option<u64>,

    /// Only include functions, or files with a function, of cyclomatic complexity >= N.
    #[arg(long, value_name = "N", requires = "by")]
    min_cyclomatic: Option<u64>,

    /// Only include functions, or files with a function, nested >= N levels deep.
    #[arg(long, value_name = "N", requires = "by")]
    min_nesting: Option<u64>,

    /// Only include functions, or files with a function, with >= N exits.
    #[arg(long, value_name = "N", requires = "by")]
    min_exits: Option<u64>,

    /// Only include functions, or files with a function, >= N lines long.
    #[arg(long, value_name = "N", requires = "by")]
    min_lines: Option<usize>,

    /// How many path components name a directory in `--by dir` (default: 2).
    #[arg(long, value_name = "N", requires = "by")]
    depth: Option<NonZeroUsize>,

    #[command(flatten)]
    discovery: DiscoveryArgs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ReportUnit {
    /// One row per directory.
    Dir,
    /// One row per file.
    File,
    /// One row per function, with its `file:line`.
    Function,
    /// One row per range of each metric, with how many functions are in it.
    Range,
}

impl ReportArgs {
    /// Requested view: the totals, or one row per directory, file, function, or range.
    #[must_use]
    pub const fn view(&self) -> ViewMode {
        match self.by {
            None => ViewMode::Overview,
            Some(ReportUnit::Dir) => ViewMode::Dirs,
            Some(ReportUnit::File) => ViewMode::Files,
            Some(ReportUnit::Function) => ViewMode::Functions,
            Some(ReportUnit::Range) => ViewMode::Ranges,
        }
    }

    /// Fail when an option was passed that means nothing for `--by`'s unit.
    fn check_options_fit_unit(&self) -> Result<(), Error> {
        const RANKED: &str = "--by dir`, `--by file`, or `--by function";
        const NARROWED: &str = "--by file`, `--by function`, or `--by range";

        // clap already rejects these options without `--by`.
        let Some(unit) = self.by else {
            return Ok(());
        };
        let ranked = unit != ReportUnit::Range;
        let narrowed = unit != ReportUnit::Dir;
        let options = [
            ("--sort", self.sort.is_some(), ranked, RANKED),
            ("--top", self.rows.top_given(), ranked, RANKED),
            ("--all", self.rows.all_given(), ranked, RANKED),
            (
                "--depth",
                self.depth.is_some(),
                unit == ReportUnit::Dir,
                "--by dir",
            ),
            (
                "--min-cognitive",
                self.min_cognitive.is_some(),
                narrowed,
                NARROWED,
            ),
            (
                "--min-cyclomatic",
                self.min_cyclomatic.is_some(),
                narrowed,
                NARROWED,
            ),
            (
                "--min-nesting",
                self.min_nesting.is_some(),
                narrowed,
                NARROWED,
            ),
            ("--min-exits", self.min_exits.is_some(), narrowed, NARROWED),
            ("--min-lines", self.min_lines.is_some(), narrowed, NARROWED),
        ];
        match options
            .into_iter()
            .find(|(_, given, fits, _)| *given && !*fits)
        {
            Some((option, _, _, needs)) => Err(Error::OptionNeedsUnit { option, needs }),
            None => Ok(()),
        }
    }

    /// Minimum thresholds for the functions that `--by` lists or counts.
    #[must_use]
    pub const fn metric_filters(&self) -> MetricFilters {
        let mut filters = MetricFilters::new();
        if let Some(min) = self.min_cognitive {
            filters = filters.with_min_cognitive(min);
        }
        if let Some(min) = self.min_cyclomatic {
            filters = filters.with_min_cyclomatic(min);
        }
        if let Some(min) = self.min_nesting {
            filters = filters.with_min_nesting(min);
        }
        if let Some(min) = self.min_exits {
            filters = filters.with_min_exits(min);
        }
        if let Some(min) = self.min_lines {
            filters = filters.with_min_lines(min);
        }
        filters
    }

    /// Build file-discovery options for this report (skipping duplication when unused).
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        let options = self.discovery.walk_options(config)?;
        Ok(match (self.view(), self.discovery.output_format()) {
            (ViewMode::Files | ViewMode::Functions | ViewMode::Ranges, OutputFormat::Text) => {
                options.without_duplication()
            }
            (ViewMode::Overview | ViewMode::Dirs, OutputFormat::Text)
            | (
                ViewMode::Overview
                | ViewMode::Dirs
                | ViewMode::Files
                | ViewMode::Functions
                | ViewMode::Ranges,
                OutputFormat::Json,
            ) => options,
        })
    }

    /// Build output rendering options, failing when an option does not apply to `--by`'s unit.
    pub fn render_options(&self, color: ColorPreference) -> Result<RenderOptions, Error> {
        self.check_options_fit_unit()?;
        let format = self.discovery.output_format();
        let options = RenderOptions::new(
            self.view(),
            format,
            self.sort.unwrap_or(SortKey::Cognitive).into(),
            self.rows.limit(format),
        )
        .with_color(color)
        .with_filters(self.metric_filters());
        Ok(match self.depth {
            Some(depth) => options.with_dir_depth(depth),
            None => options,
        })
    }

    pub(super) fn run<W: Write>(
        &self,
        color: ColorPreference,
        writer: &mut W,
    ) -> Result<(), Failure> {
        let render_options = self.render_options(color).map_err(Failure::Usage)?;
        let paths = resolve_paths(&self.paths);
        let config = load_config_for(self.discovery.config_path(), &paths)?;
        let walk_options = self.walk_options(&config).map_err(Failure::Usage)?;
        let report = analyze_paths(&paths, config.registry(), &walk_options)?;
        Ok(render::report(&report, render_options, writer)?)
    }
}
