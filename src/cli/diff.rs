//! `bp diff`.

use std::io::Write;

use camino::Utf8PathBuf;
use clap::Args;

use super::Failure;
use super::analysis::DiscoveryArgs;
use super::analysis::DuplicationArgs;
use super::analysis::SortKey;
use super::analysis::load_config_for;
use super::analysis::resolve_paths;
use crate::diff::DiffSpec;
use crate::diff::analyze_diff_spec;
use crate::render;
use crate::render::ColorPreference;
use crate::render::RenderOptions;
use crate::render::ViewMode;

pub(super) const AFTER_LONG_HELP: &str = "\
What is compared:
  REF           The working tree, including untracked files that are not ignored, against REF (default: HEAD). When REF is a branch that has moved on, this also counts what it gained; use REF...HEAD for a branch's own changes.
  BASE..HEAD    Commit HEAD against commit BASE, ignoring the working tree.
  BASE...HEAD   Commit HEAD against the merge base of BASE and HEAD: only the branch's own changes, as in a pull request. Ignores the working tree.
Pass PATHs after `--` to limit the comparison.

Output:
  A summary line of added, changed, and removed functions with the net change in cognitive and cyclomatic complexity, then one row per touched function sorted by --sort, every one unless --top is given. Added functions show `+value`, removed functions `-value`, and changed functions `before->after (delta)`.
  Duplicates introduced: clusters the change creates, whether the block repeats within changed files or copies code from files the change did not touch, listed as in `bp duplicates`. --snippet adds each block's first 3 lines, and --normalized also matches copies of logic that differ only in identifier names or literal values, as in `bp duplicates`.
  --json names the comparison in `range` (`working_tree`, `two_dot`, or `three_dot`) with `base_ref`, `head_ref` for commit ranges, and `merge_base` for the commit a three-dot range compared against.

Missing language packs:
  Changed files whose official language pack is not installed cannot be compared. The output counts them per language and gives the `bp lang add` command to run: in place of the comparison when no changed file could be compared, otherwise in a `Skipped` line after it. --json lists them in `uninstalled_packs`, left out when empty. Only files the comparison would have covered count, and none do when --lang is given. The exit status stays 0.

Examples:
  bp diff
  bp diff main --top 20
  bp diff main...HEAD
  bp diff v1.2.0..v1.3.0
  bp diff main -- src
  bp diff --normalized --snippet
  bp diff --json";

/// Arguments for `bp diff`.
#[derive(Debug, Args)]
pub struct DiffArgs {
    /// Git ref or range to compare (`REF` vs working tree, `BASE..HEAD`, or `BASE...HEAD`).
    #[arg(value_name = "REF", default_value = "HEAD")]
    base_ref: String,

    /// Files or directories to compare (defaults to current directory).
    #[arg(value_name = "PATH", last = true)]
    paths: Vec<Utf8PathBuf>,

    /// Metric that ranks the functions, highest first.
    #[arg(long, value_enum, default_value_t = SortKey::Cognitive)]
    sort: SortKey,

    /// Limit how many functions and duplicates are shown (default: all of them).
    #[arg(long, value_name = "N")]
    top: Option<usize>,

    #[command(flatten)]
    duplication: DuplicationArgs,

    #[command(flatten)]
    discovery: DiscoveryArgs,
}

impl DiffArgs {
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
            .map_err(Failure::Usage)?
            .with_duplication(self.duplication.duplication(&config));
        let spec = DiffSpec::parse(&self.base_ref);
        let report = analyze_diff_spec(&paths, &spec, config.registry(), &walk_options)?;
        let options = RenderOptions::new(
            ViewMode::Overview,
            self.discovery.output_format(),
            self.sort.into(),
            self.top,
        )
        .with_color(color)
        .with_snippet(self.duplication.snippet());
        Ok(render::diff(&report, options, writer)?)
    }
}
