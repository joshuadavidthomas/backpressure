//! `bp hotspots`.

use std::io::Write;

use camino::Utf8PathBuf;
use clap::Args;
use clap::ValueEnum;

use super::Failure;
use super::analysis::DiscoveryArgs;
use super::analysis::RowArgs;
use super::analysis::load_config_for;
use super::analysis::resolve_paths;
use crate::churn::DEFAULT_CHURN_WINDOW;
use crate::churn::HotspotSort;
use crate::churn::analyze_hotspots;
use crate::render;
use crate::render::ColorPreference;
use crate::render::HotspotsRenderOptions;

pub(super) const AFTER_LONG_HELP: &str = "\
Ranks files by score = commits * max_cog: how many commits touched the file within --since, times the cognitive complexity of its most complex function. Complex code that changes often costs the most to maintain; complex code nobody touches can usually wait.

Output:
  score     commits * max_cog.
  commits   Commits that touched the file within the --since window.
  max_cog   Cognitive complexity of the file's most complex function.
  tot_cog   Total cognitive complexity of all the file's functions.
  max_nest  Deepest control-flow nesting in the file.
  lines     Total lines in the file.
  When rows are left out, a last line says how many there are. --json has every row unless --top is given.

Missing language packs:
  Files whose official language pack is not installed cannot be ranked. The output counts them per language and gives the `bp lang add` command to run: in place of the table when no file could be analyzed, otherwise in a `Skipped` line after it. --json lists them in `uninstalled_packs`, left out when empty. None are counted when --lang is given. The exit status stays 0.

--since accepts a number followed by d, w, m, or y (days, weeks, months, years), or any date `git log --since` understands.

Examples:
  bp hotspots
  bp hotspots --since 1y src
  bp hotspots --sort churn --top 20
  bp hotspots --since 2026-01-01 --json";

/// Arguments for `bp hotspots`.
#[derive(Debug, Args)]
pub struct HotspotsArgs {
    /// Files or directories to analyze (defaults to current directory).
    #[arg(value_name = "PATH")]
    paths: Vec<Utf8PathBuf>,

    /// Git history window for commit counts (e.g. `30d`, `90d`, `6m`, `1y`, or any `git log --since` expression).
    #[arg(long, value_name = "WINDOW", default_value = DEFAULT_CHURN_WINDOW)]
    since: String,

    /// What ranks the files, highest first.
    #[arg(long, value_enum, default_value_t = HotspotSortArg::Hotspot)]
    sort: HotspotSortArg,

    #[command(flatten)]
    rows: RowArgs,

    #[command(flatten)]
    discovery: DiscoveryArgs,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum HotspotSortArg {
    /// Churn-weighted score (`commits * max_cognitive`).
    Hotspot,
    /// Git commit count within the `--since` window.
    Churn,
    /// Highest single-function cognitive complexity in the file.
    Cognitive,
    /// Highest single-function cyclomatic complexity in the file.
    Cyclomatic,
    /// Maximum control-flow nesting depth in the file.
    Nesting,
    /// Total line count in the file.
    Lines,
}

impl From<HotspotSortArg> for HotspotSort {
    fn from(arg: HotspotSortArg) -> Self {
        match arg {
            HotspotSortArg::Hotspot => Self::Hotspot,
            HotspotSortArg::Churn => Self::Churn,
            HotspotSortArg::Cognitive => Self::Cognitive,
            HotspotSortArg::Cyclomatic => Self::Cyclomatic,
            HotspotSortArg::Nesting => Self::Nesting,
            HotspotSortArg::Lines => Self::Lines,
        }
    }
}

impl HotspotsArgs {
    /// Build output rendering options.
    #[must_use]
    pub fn render_options(&self, color: ColorPreference) -> HotspotsRenderOptions {
        let format = self.discovery.output_format();
        HotspotsRenderOptions::new(format, self.sort.into(), self.rows.limit(format))
            .with_color(color)
    }

    pub(super) fn run<W: Write>(
        &self,
        color: ColorPreference,
        writer: &mut W,
    ) -> Result<(), Failure> {
        let paths = resolve_paths(&self.paths);
        let config = load_config_for(self.discovery.config_path(), &paths)?;
        let walk_options = self
            .discovery
            .walk_options(&config)
            .map_err(Failure::Usage)?;
        let report = analyze_hotspots(&paths, &self.since, config.registry(), &walk_options)?;
        Ok(render::hotspots(
            &report,
            self.render_options(color),
            writer,
        )?)
    }
}
