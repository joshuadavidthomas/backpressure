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
  Without --by, totals: file, function, and line counts per language, with each language's average and maximum cognitive complexity and duplication share; then for each metric its total, average, median (p50), 95th percentile (p95), maximum, and worst function. Nesting has no total and NPath has neither total nor average, shown as `-`: a sum of depths means nothing, and NPath values span so many orders of magnitude that the largest one decides both. Last, how many functions fall in each band of cognitive complexity (0, 1-5, 6-15, 16-30, 31+), and how much of the total each band holds: whether complexity is spread out or concentrated in a few functions.
  --by dir       Total and maximum cognitive and cyclomatic complexity, maximum nesting, duplicated lines and their share, and file, function, and line counts. Files are grouped by their first --depth path components; top-level files are under `.`.
  --by file      The highest value of each metric among the file's functions, plus function and line counts. --sort lines ranks by the file's own length.
  --by function  Every metric and the function's `file:line`, ready for `bp explain`.
  When rows are left out, a last line says how many there are. --json has every row unless --top is given.
  --json always includes the totals in `overview`, `complexity`, and `cognitive_bands`, plus the rows of --by in `dirs`, `files`, or `functions`.

Missing language packs:
  Files whose official language pack is not installed cannot be analyzed. The output counts them per language and gives the `bp lang add` command to run: in place of the report when no file could be analyzed, otherwise in a `Skipped` line after it. --json lists them in `uninstalled_packs`, left out when empty. None are counted when --lang is given. The exit status stays 0.

PATHs default to the current directory. bp respects `.gitignore`, skips hidden directories, and skips `exclude` patterns from `.bp.toml` except for paths named on the command line.

Examples:
  bp report
  bp report --by function
  bp report --by function --sort nesting src
  bp report --by function --min-nesting 4 --all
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

    /// List the worst directories, files, or functions instead of the totals.
    #[arg(long, value_enum, value_name = "UNIT")]
    by: Option<ReportUnit>,

    /// Metric that ranks the rows of `--by`, highest first.
    #[arg(long, value_enum, value_name = "METRIC", requires = "by", default_value_t = SortKey::Cognitive)]
    sort: SortKey,

    #[command(flatten)]
    rows: RowArgs,

    /// Only list functions, or files with a function, of cognitive complexity >= N. Several `--min-*` options must all hold for the same function.
    #[arg(long, value_name = "N", requires = "by")]
    min_cognitive: Option<u64>,

    /// Only list functions, or files with a function, of cyclomatic complexity >= N.
    #[arg(long, value_name = "N", requires = "by")]
    min_cyclomatic: Option<u64>,

    /// Only list functions, or files with a function, nested >= N levels deep.
    #[arg(long, value_name = "N", requires = "by")]
    min_nesting: Option<u64>,

    /// Only list functions, or files with a function, with >= N exits.
    #[arg(long, value_name = "N", requires = "by")]
    min_exits: Option<u64>,

    /// Only list functions, or files with a function, >= N lines long.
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
}

impl ReportArgs {
    /// Requested view: the totals, or one row per directory, file, or function.
    #[must_use]
    pub const fn view(&self) -> ViewMode {
        match self.by {
            None => ViewMode::Overview,
            Some(ReportUnit::Dir) => ViewMode::Dirs,
            Some(ReportUnit::File) => ViewMode::Files,
            Some(ReportUnit::Function) => ViewMode::Functions,
        }
    }

    /// Minimum thresholds for the rows of `--by function` and `--by file`.
    ///
    /// Fails when one is given with `--by dir`, which it could not narrow.
    pub fn metric_filters(&self) -> Result<MetricFilters, Error> {
        let given = [
            ("--min-cognitive", self.min_cognitive.is_some()),
            ("--min-cyclomatic", self.min_cyclomatic.is_some()),
            ("--min-nesting", self.min_nesting.is_some()),
            ("--min-exits", self.min_exits.is_some()),
            ("--min-lines", self.min_lines.is_some()),
        ];
        if self.by == Some(ReportUnit::Dir)
            && let Some((option, _)) = given.into_iter().find(|(_, given)| *given)
        {
            return Err(Error::OptionNeedsUnit {
                option,
                needs: "--by function` or `--by file",
            });
        }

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
        Ok(filters)
    }

    /// Build file-discovery options for this report (skipping duplication when unused).
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        let options = self.discovery.walk_options(config)?;
        Ok(match (self.view(), self.discovery.output_format()) {
            (ViewMode::Files | ViewMode::Functions, OutputFormat::Text) => {
                options.without_duplication()
            }
            (ViewMode::Overview | ViewMode::Dirs, OutputFormat::Text)
            | (
                ViewMode::Overview | ViewMode::Dirs | ViewMode::Files | ViewMode::Functions,
                OutputFormat::Json,
            ) => options,
        })
    }

    /// Build output rendering options, failing when an option does not apply to `--by`'s unit.
    pub fn render_options(&self, color: ColorPreference) -> Result<RenderOptions, Error> {
        let format = self.discovery.output_format();
        let options = RenderOptions::new(
            self.view(),
            format,
            self.sort.into(),
            self.rows.limit(format),
        )
        .with_color(color)
        .with_filters(self.metric_filters()?);
        match (self.depth, self.by) {
            (None, _) => Ok(options),
            (Some(depth), Some(ReportUnit::Dir)) => Ok(options.with_dir_depth(depth)),
            (Some(_), None | Some(ReportUnit::File | ReportUnit::Function)) => {
                Err(Error::OptionNeedsUnit {
                    option: "--depth",
                    needs: "--by dir",
                })
            }
        }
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
