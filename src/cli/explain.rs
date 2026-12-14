//! `bp explain`.

use std::io::Write;

use camino::Utf8PathBuf;
use clap::ArgAction;
use clap::Args;

use super::Failure;
use super::analysis::SortKey;
use super::flag;
use crate::config::load_config;
use crate::error::Error;
use crate::explain::ExplainOptions;
use crate::explain::ExplainTarget;
use crate::explain::explain_target;
use crate::report::ColorPreference;
use crate::report::OutputFormat;
use crate::report::RenderOptions;
use crate::report::ViewMode;
use crate::report::render_explain;

pub(super) const AFTER_LONG_HELP: &str = "\
TARGET is a file, or `FILE:LINE` to explain the innermost function spanning that line. A file alone explains every function in it, sorted by --sort; --function NAME selects functions by name.

Output:
  Each function prints its location and metric totals, then one row per line that contributes to them:
  cog     Cognitive increment. `+N (1+P)` is 1 for the construct plus P for the nesting around it; `-` adds nothing.
  cyc     Cyclomatic increment, or `-`.
  depth   Control-flow nesting depth of the construct; `(peak)` marks the deepest level, which is the function's nesting score.
  role    The construct as written in the source: if, else, match, case, for, catch, &&, return, and so on.
  source  The line's code, truncated to 100 characters.
  The cog column sums to the function's cognitive score and the cyc column to its cyclomatic score minus 1. Return, throw, and similar rows make up the exits count, which is at least 1. NPath is reported as a total only.

Examples:
  bp explain src/metrics.rs:780
  bp explain src/metrics.rs --top 5
  bp explain src/metrics.rs --function walk_flow
  bp explain script --lang rust --json";

/// Arguments for `bp explain`.
#[derive(Debug, Args)]
pub struct ExplainArgs {
    /// File (`<FILE>`) or file with 1-indexed line (`<FILE>:<LINE>`) to explain.
    #[arg(value_name = "TARGET")]
    target: String,

    /// Filter to specific function name(s); repeatable.
    #[arg(short = 'f', long = "function", value_name = "NAME")]
    functions: Vec<String>,

    /// Path to a backpressure TOML config defining external languages.
    #[arg(long, value_name = "FILE")]
    config: Option<Utf8PathBuf>,

    /// Override language detection for `<TARGET>` (canonical slug or alias).
    #[arg(long = "lang", value_name = "LANG")]
    language: Option<String>,

    /// Sort key when explaining multiple functions in a file.
    #[arg(long, value_enum, default_value_t = SortKey::Cognitive)]
    sort: SortKey,

    /// Limit number of functions shown.
    #[arg(long, value_name = "N")]
    top: Option<usize>,

    /// Output machine-readable JSON.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "json",
        value_parser = flag(OutputFormat::Json, OutputFormat::Text)
    )]
    json: OutputFormat,
}

impl ExplainArgs {
    pub(super) fn run<W: Write>(
        &self,
        color: ColorPreference,
        writer: &mut W,
    ) -> Result<(), Failure> {
        let target = ExplainTarget::parse(&self.target).map_err(Failure::Usage)?;
        let config = load_config(target.path(), self.config.as_deref())?;
        let options = ExplainOptions::new()
            .with_language(self.language.clone())
            .with_functions(self.functions.clone());
        // A `--lang` that names no language is a usage error, like an unknown `--lang` elsewhere.
        let explanation = explain_target(&target, config.registry(), &options).map_err(|err| {
            if matches!(err, Error::UnknownLanguage { .. }) {
                Failure::Usage(err)
            } else {
                Failure::Failed(err)
            }
        })?;
        let render_options =
            RenderOptions::new(ViewMode::Functions, self.json, self.sort.into(), self.top)
                .with_color(color);
        Ok(render_explain(&explanation, render_options, writer)?)
    }
}
