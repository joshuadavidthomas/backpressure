//! `bp duplicates`.

use std::io::Write;

use camino::Utf8PathBuf;
use clap::Args;
use clap::ValueEnum;

use super::Failure;
use super::analysis::DiscoveryArgs;
use super::analysis::DuplicationArgs;
use super::analysis::RowArgs;
use super::analysis::load_config_for;
use super::analysis::resolve_paths;
use crate::config::Config;
use crate::dupes::DuplicateSort;
use crate::error::Error;
use crate::render;
use crate::render::ColorPreference;
use crate::render::DuplicateLayout;
use crate::render::DuplicatesRenderOptions;
use crate::render::SnippetMode;
use crate::walk::WalkOptions;
use crate::walk::analyze_paths;

pub(super) const AFTER_LONG_HELP: &str = "\
Duplicates are maximal runs of Tree-sitter leaf tokens, ignoring comments and whitespace, that occur at least twice and meet --min-tokens and --min-lines. --normalized also matches copies that differ only in identifier names or literal values, as long as they contain a branch, loop, exception handler, boolean operator, or jump: renamed imports, lists, tables, and dictionaries all look alike once names and values are ignored, so those still have to match exactly. A `[duplicates]` table in `.bp.toml` sets the defaults.

Output:
  --by cluster  Each repeated block's copy count, token count, line span, and language, followed by every location and its enclosing function. --snippet adds the block's first 3 lines.
  --by file     One row per file with duplicates: duplicated lines, total lines, their share, and cluster count, most duplicated lines first.
  When clusters or files are left out, a last line says how many there are. --json has every one unless --top is given.
  --json gives the number of `files` analyzed and `duplication` totals, with the clusters in `duplicates` or the rows of --by file in `duplicate_files`.

Missing language packs:
  Files whose official language pack is not installed cannot be searched. The output counts them per language and gives the `bp lang add` command to run: in place of the duplicates when no file could be analyzed, otherwise in a `Skipped` line after them. --json lists them in `uninstalled_packs`, left out when empty. None are counted when --lang is given. The exit status stays 0.

PATHs default to the current directory, and only copies within them are found. bp respects `.gitignore`, skips hidden directories, and skips `exclude` patterns from `.bp.toml` except for paths named on the command line.

Examples:
  bp duplicates
  bp duplicates src --snippet
  bp duplicates --sort lines --top 5
  bp duplicates --by file tests
  bp duplicates --normalized";

/// Arguments for `bp duplicates`.
#[derive(Debug, Args)]
pub struct DuplicatesArgs {
    /// Files or directories to analyze (defaults to current directory).
    #[arg(value_name = "PATH")]
    paths: Vec<Utf8PathBuf>,

    /// What to list.
    #[arg(long, value_enum, value_name = "UNIT", default_value_t = DuplicateUnit::Cluster)]
    by: DuplicateUnit,

    /// What ranks the rows of `--by cluster`, highest first (default: impact).
    #[arg(long, value_enum, value_name = "KEY")]
    sort: Option<DuplicateSortArg>,

    #[command(flatten)]
    rows: RowArgs,

    #[command(flatten)]
    duplication: DuplicationArgs,

    #[command(flatten)]
    discovery: DiscoveryArgs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum DuplicateUnit {
    /// Each repeated block, with every place it occurs.
    Cluster,
    /// Each file, with how much of it is duplicated.
    File,
}

impl From<DuplicateUnit> for DuplicateLayout {
    fn from(unit: DuplicateUnit) -> Self {
        match unit {
            DuplicateUnit::Cluster => Self::Clusters,
            DuplicateUnit::File => Self::ByFile,
        }
    }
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

impl DuplicatesArgs {
    /// Build file-discovery options from these arguments and `config`.
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        Ok(self
            .discovery
            .walk_options(config)?
            .with_duplication(self.duplication.duplication(config)))
    }

    /// Build output rendering options, failing when an option does not apply to `--by`'s unit.
    pub fn render_options(&self, color: ColorPreference) -> Result<DuplicatesRenderOptions, Error> {
        let snippet = self.duplication.snippet();
        if self.by == DuplicateUnit::File {
            let cluster_only = [
                ("--sort", self.sort.is_some()),
                ("--snippet", snippet == SnippetMode::Preview),
            ];
            if let Some((option, _)) = cluster_only.into_iter().find(|(_, given)| *given) {
                return Err(Error::OptionNeedsUnit {
                    option,
                    needs: "--by cluster",
                });
            }
        }
        let format = self.discovery.output_format();
        let options = DuplicatesRenderOptions::new(format, self.rows.limit(format))
            .with_layout(self.by.into())
            .with_snippet(snippet)
            .with_color(color);
        Ok(match self.sort {
            Some(sort) => options.with_sort(sort.into()),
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
        Ok(render::duplicates(&report, render_options, writer)?)
    }
}
