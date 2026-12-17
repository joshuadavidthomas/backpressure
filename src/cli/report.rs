//! `bp report`.

use std::io::Write;
use std::num::NonZeroUsize;

use camino::Utf8PathBuf;
use clap::ArgAction;
use clap::Args;
use clap::ValueEnum;

use super::Failure;
use super::analysis::AnalysisArgs;
use super::analysis::MinLinesTarget;
use super::analysis::SortKey;
use super::analysis::load_config_for;
use super::analysis::resolve_paths;
use super::flag;
use crate::config::Config;
use crate::dupes::DuplicateSort;
use crate::error::Error;
use crate::render;
use crate::render::ColorPreference;
use crate::render::DuplicateLayout;
use crate::render::MetricFilters;
use crate::render::OutputFormat;
use crate::render::RenderOptions;
use crate::render::ViewMode;
use crate::walk::WalkOptions;
use crate::walk::analyze_paths;

pub(super) const AFTER_LONG_HELP: &str = "\
Views (default: the overview):
  (none)        Overview: file, function, and line counts per language, with each language's average and maximum cognitive complexity and duplication share; then for each metric its total, average, median (p50), 95th percentile (p95), maximum, and worst function. Nesting has no total and NPath has neither total nor average, shown as `-`: a sum of depths means nothing, and NPath values span so many orders of magnitude that the largest one decides both.
  --dirs        One row per directory, grouping files by their first --depth path components (default: 2; top-level files group under `.`): total and maximum cognitive and cyclomatic complexity, maximum nesting, duplicated lines and their share, and file, function, and line counts.
  --files       One row per file: the highest value of each metric among its functions, plus function and line counts.
  --functions   One row per function: every metric and its `file:line`.
  --metric M    One metric across all functions: percentiles from p50 to p99 and the maximum, how many functions fall in each of five bands (for cognitive: 0, 1-5, 6-15, 16-30, 31+), and the worst functions (default: 20).
  --duplicates  Duplicate clusters: each repeated block's copy count, token count, line span, and language, followed by every location and its enclosing function. --snippet adds the block's first 3 lines; --by-file shows one row per file instead: duplicated lines, total lines, their share, and cluster count.

Rows sort by --sort and duplicate clusters by --dupe-sort, highest first; --top N keeps the first N rows or clusters.

--json always includes the overview's `overview` and `complexity` objects, plus the view's own `functions`, `files`, `dirs`, `metric`, `duplicates`, or `duplicate_files` key.

Thresholds apply to --functions, --files, and --metric: --min-cognitive, --min-cyclomatic, --min-nesting, --min-exits, and --min-lines keep only functions at or above every threshold given, with --min-lines comparing function length. --files keeps files with at least one such function or, when --min-lines is the only threshold, files at least that many lines long. In the other views --min-lines sets the minimum line span of duplicate blocks.

Duplicates are maximal runs of Tree-sitter leaf tokens, ignoring comments and whitespace, that occur at least twice and meet --min-tokens and --min-lines. --normalized also matches copies that differ only in identifier names or literal values, as long as they contain a branch, loop, exception handler, boolean operator, or jump: renamed imports, lists, tables, and dictionaries all look alike once names and values are ignored, so those still have to match exactly. A `[duplicates]` table in `.bp.toml` sets the defaults.

Missing language packs:
  Files whose official language pack is not installed cannot be analyzed. Every view counts them per language and gives the `bp lang add` command to run: in place of the view when no file could be analyzed, otherwise in a `Skipped` line after it. --json lists them in `uninstalled_packs`, left out when empty. None are counted when --lang is given. The exit status stays 0.

PATHs default to the current directory. bp respects `.gitignore`, skips hidden directories, and skips `exclude` patterns from `.bp.toml` except for paths named on the command line.

Examples:
  bp report
  bp report --functions --top 20
  bp report --functions src --sort nesting --top 10
  bp report --functions --min-nesting 4
  bp report --dirs --depth 1
  bp report --metric cognitive
  bp report --files --lang rust
  bp report --duplicates --top 10
  bp report --duplicates --snippet --dupe-sort lines
  bp report --duplicates --by-file
  bp report -g 'src/**' --exclude 'src/generated/**'";

/// Arguments for `bp report`.
#[derive(Debug, Args)]
pub struct ReportArgs {
    /// Files or directories to analyze (defaults to current directory).
    #[arg(value_name = "PATH")]
    paths: Vec<Utf8PathBuf>,

    /// Show per-file complexity summary.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "files",
        conflicts_with_all = ["functions", "dirs", "duplicates", "metric"],
        value_parser = flag(ViewMode::Files, ViewMode::Overview)
    )]
    files: ViewMode,

    /// Show per-function complexity details.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "functions",
        conflicts_with_all = ["files", "dirs", "duplicates", "metric"],
        value_parser = flag(ViewMode::Functions, ViewMode::Overview)
    )]
    functions: ViewMode,

    /// Show per-directory complexity and duplication rollup.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "dirs",
        conflicts_with_all = ["files", "functions", "duplicates", "metric"],
        value_parser = flag(ViewMode::Dirs, ViewMode::Overview)
    )]
    dirs: ViewMode,

    /// Directory component depth for `--dirs` grouping (default: 2).
    #[arg(long, value_name = "N", requires = "dirs")]
    depth: Option<NonZeroUsize>,

    /// Show duplicate code clusters across analyzed files.
    #[arg(
        long,
        alias = "dupes",
        action = ArgAction::SetTrue,
        overrides_with = "duplicates",
        conflicts_with_all = ["files", "functions", "dirs", "metric"],
        value_parser = flag(ViewMode::Duplicates, ViewMode::Overview)
    )]
    duplicates: ViewMode,

    /// Show distribution, bands, and worst functions for a single metric.
    #[arg(
        long,
        value_enum,
        value_name = "METRIC",
        conflicts_with_all = ["files", "functions", "dirs", "duplicates"]
    )]
    metric: Option<SortKey>,

    /// Only include functions (or files with a matching function) with cognitive complexity >= N.
    #[arg(long, value_name = "N")]
    min_cognitive: Option<u64>,

    /// Only include functions (or files with a matching function) with cyclomatic complexity >= N.
    #[arg(long, value_name = "N")]
    min_cyclomatic: Option<u64>,

    /// Only include functions (or files with a matching function) with nesting depth >= N.
    #[arg(long, value_name = "N")]
    min_nesting: Option<u64>,

    /// Only include functions (or files with a matching function) with exit count >= N.
    #[arg(long, value_name = "N")]
    min_exits: Option<u64>,

    /// Sort key for `--duplicates` clusters.
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        requires = "duplicates",
        default_value_t = DuplicateSortArg::Impact
    )]
    dupe_sort: DuplicateSortArg,

    /// Roll up `--duplicates` into a per-file table sorted descending by duplicated lines.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "by_file",
        requires = "duplicates",
        value_parser = flag(DuplicateLayout::ByFile, DuplicateLayout::Clusters)
    )]
    by_file: DuplicateLayout,

    #[command(flatten)]
    analysis: AnalysisArgs,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DuplicateSortArg {
    /// Total duplicated tokens `(occurrences - 1) * tokens`.
    Impact,
    /// Token count per occurrence.
    Tokens,
    /// Line span per occurrence.
    Lines,
    /// Number of occurrences in the cluster.
    Count,
}

impl From<DuplicateSortArg> for DuplicateSort {
    fn from(arg: DuplicateSortArg) -> Self {
        match arg {
            DuplicateSortArg::Impact => Self::Impact,
            DuplicateSortArg::Tokens => Self::Tokens,
            DuplicateSortArg::Lines => Self::Lines,
            DuplicateSortArg::Count => Self::Count,
        }
    }
}

impl ReportArgs {
    /// Discovery, filtering, and output options.
    #[must_use]
    pub const fn analysis(&self) -> &AnalysisArgs {
        &self.analysis
    }

    /// Requested view: overview, `--dirs`, `--files`, `--functions`, `--metric`, or `--duplicates`.
    #[must_use]
    pub fn view(&self) -> ViewMode {
        // `--files`, `--functions`, `--dirs`, `--duplicates`, and `--metric` conflict.
        if let Some(metric) = self.metric {
            ViewMode::Metric(metric.into())
        } else if self.duplicates == ViewMode::Duplicates {
            self.duplicates
        } else if self.dirs == ViewMode::Dirs {
            self.dirs
        } else if self.functions == ViewMode::Functions {
            self.functions
        } else {
            self.files
        }
    }

    /// Configured minimum-threshold filters for `--functions`, `--files`, and `--metric`.
    #[must_use]
    pub fn metric_filters(&self) -> MetricFilters {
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
        if let Some(min) = self.analysis.min_lines() {
            filters = filters.with_min_lines(min);
        }
        filters
    }

    /// Build file-discovery options for this report view (skipping duplication when unused).
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        let view = self.view();
        let min_lines_target = match view {
            ViewMode::Overview | ViewMode::Dirs | ViewMode::Duplicates => {
                MinLinesTarget::Duplication
            }
            ViewMode::Files | ViewMode::Functions | ViewMode::Metric(_) => {
                MinLinesTarget::MetricFilter
            }
        };
        let opts = self.analysis.walk_options_for(config, min_lines_target)?;
        Ok(match (view, self.analysis.output_format()) {
            (ViewMode::Files | ViewMode::Functions | ViewMode::Metric(_), OutputFormat::Text) => {
                opts.without_duplication()
            }
            (ViewMode::Overview | ViewMode::Dirs | ViewMode::Duplicates, OutputFormat::Text)
            | (
                ViewMode::Overview
                | ViewMode::Files
                | ViewMode::Functions
                | ViewMode::Dirs
                | ViewMode::Duplicates
                | ViewMode::Metric(_),
                OutputFormat::Json,
            ) => opts,
        })
    }

    /// Build output rendering options for this report invocation.
    #[must_use]
    pub fn render_options(&self, color: ColorPreference) -> RenderOptions {
        let mut options = self
            .analysis
            .render_options(self.view(), color)
            .with_filters(self.metric_filters())
            .with_duplicate_sort(self.dupe_sort.into())
            .with_duplicate_layout(self.by_file);
        if let Some(depth) = self.depth {
            options = options.with_dir_depth(depth);
        }
        options
    }

    pub(super) fn run<W: Write>(
        &self,
        color: ColorPreference,
        writer: &mut W,
    ) -> Result<(), Failure> {
        let paths = resolve_paths(&self.paths);
        let config = load_config_for(self.analysis.config_path(), &paths)?;
        let walk_options = self.walk_options(&config).map_err(Failure::Usage)?;
        let report = analyze_paths(&paths, config.registry(), &walk_options)?;
        Ok(render::report(&report, self.render_options(color), writer)?)
    }
}
