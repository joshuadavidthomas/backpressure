//! The `bp` command line: parsing, help text, and running each command.
//!
//! This module holds what every command shares: the top-level parser, the global flags, and how a
//! failure becomes an exit status. Each command lives in its own submodule with its arguments,
//! its help text, and the code that runs it.

use std::io::BufWriter;
use std::io::Write;
use std::process::ExitCode;

use clap::Parser;
use clap::Subcommand;
use clap::ValueEnum;
use clap::builder::BoolishValueParser;
use clap::builder::TypedValueParser;

use crate::error::Error;
use crate::render::ColorPreference;

mod analysis;
mod diff;
mod duplicates;
mod explain;
mod hotspots;
mod lang;
mod report;
mod selfupdate;
mod skill;

pub use analysis::DiscoveryArgs;
pub use analysis::DuplicationArgs;
pub use analysis::RowArgs;
pub use diff::DiffArgs;
pub use duplicates::DuplicatesArgs;
pub use explain::ExplainArgs;
pub use hotspots::HotspotsArgs;
pub use lang::CacheCommand;
pub use lang::LangCommand;
pub use lang::ListScope;
pub use report::ReportArgs;
pub use selfupdate::SelfCommand;
pub use skill::SkillCommand;

const LONG_ABOUT: &str = "\
Code complexity backpressure via Tree-sitter.

bp is triage, not a score to chase: judge clarity from the code itself. Inherently algorithmic code (parsers, state machines, layout engines) legitimately scores high—leave it intact when it reads cleanly.";

const AFTER_LONG_HELP: &str = "\
While writing code:
  Run `bp diff` after each function or piece of a feature, not just at the end. It shows how the functions you touched changed and which duplicates you introduced. Simplify each sharp complexity jump or new duplicate while the code is fresh, or tell the user the tradeoff.

When reviewing a branch:
  `bp diff main...HEAD` shows only what the branch changed. `bp diff main` also counts whatever main gained since the branch started.

When auditing or refactoring:
  1. `bp report` gives the overall picture, then `bp report --by function` the worst functions and `bp report --by range` how many there are. `bp hotspots` ranks the complex files that change most often, and `bp duplicates` finds repeated code.
  2. Read the flagged code, using `bp explain` to see which lines drive a function's score, to separate accidental complexity or duplication from inherent structure.
  3. Simplify accidental complexity and consolidate repeated blocks using the moves below, checking each step with `bp diff`.

Refactoring moves:
  - Flatten nesting with guard clauses and early returns; a higher `exits` count is expected and healthy.
  - Collapse branching state into enums, unions, or structs with exhaustive `match`/`switch` dispatch.
  - Use declarative pipelines (`filter`, `map`, iterators) for collection transforms.
  - Extract a cohesive sub-operation at `nesting >= 4` or high cognitive complexity; leave clear linear code inline.
  - When identical setup or context blocks repeat across call sites, push that work into the callee or context manager instead of copying it at each site.

Keeping bp current:
  `bp self check` says whether a newer release exists; `bp self update` installs it and updates your language packs. bp never checks on its own.

Exit status:
  bp exits 0 whenever analysis succeeds, whatever the numbers say: the metrics are advisory. A non-zero exit means bp itself failed, such as an invalid argument, an invalid config file, or a failed git command. `bp self check` is the exception: its exit status says whether an update is available.

Run `bp help <COMMAND>` for a command's options, output, and examples.";

#[derive(Debug, Parser)]
#[command(
    name = "bp",
    version = env!("BP_LONG_VERSION"),
    about = "Code complexity backpressure via Tree-sitter",
    long_about = LONG_ABOUT,
    after_long_help = AFTER_LONG_HELP,
    arg_required_else_help = true,
)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,

    /// Control ANSI color output.
    #[arg(long, global = true, value_enum, default_value_t = ColorArg::Auto)]
    color: ColorArg,
}

/// A `bp` command and its arguments.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Where is the complexity? Totals for the codebase, or with `--by` its worst directories, files, or functions, or how many functions are in each range of each metric.
    #[command(after_long_help = report::AFTER_LONG_HELP)]
    Report(ReportArgs),
    /// What code is repeated? Each duplicated block and every place it occurs, or the files with the most of it with `--by file`.
    #[command(after_long_help = duplicates::AFTER_LONG_HELP)]
    Duplicates(DuplicatesArgs),
    /// Which complex files change most often? Ranks files by git commits times complexity.
    #[command(after_long_help = hotspots::AFTER_LONG_HELP)]
    Hotspots(HotspotsArgs),
    /// Why does a function score high? Attributes its score line by line (`<FILE>` or `<FILE>:<LINE>`).
    #[command(after_long_help = explain::AFTER_LONG_HELP)]
    Explain(ExplainArgs),
    /// Did a change make the code worse? Complexity changes and new duplicates against a git ref or range (`REF`, `BASE..HEAD`, `BASE...HEAD`).
    #[command(after_long_help = diff::AFTER_LONG_HELP)]
    Diff(DiffArgs),
    /// Manage language packs (`add`, `list`, `remove`, `update`, `init`, `cache`). No need to check them first: analysis commands name any missing pack and how to add it.
    Lang {
        #[command(subcommand)]
        action: LangCommand,
    },
    /// Manage the companion agent skill (`install`, `show`, `status`, `remove`).
    Skill {
        #[command(subcommand)]
        action: SkillCommand,
    },
    /// Check for and install new releases of bp (`check`, `update`).
    #[command(name = "self", after_long_help = selfupdate::AFTER_LONG_HELP)]
    SelfUpdate {
        #[command(subcommand)]
        action: SelfCommand,
    },
}

impl Cli {
    /// The command requested on the command line.
    #[must_use]
    pub const fn subcommand(&self) -> &Command {
        &self.command
    }

    /// Requested color preference.
    #[must_use]
    pub fn color_preference(&self) -> ColorPreference {
        self.color.into()
    }

    /// Run the requested command, writing its output to stdout, and return bp's exit status.
    #[must_use]
    pub fn run(&self) -> ExitCode {
        let stdout = std::io::stdout();
        let mut writer = BufWriter::new(stdout.lock());
        let result = self.execute(&mut writer).and_then(|code| {
            writer.flush().map_err(Error::Write)?;
            Ok(code)
        });
        result.unwrap_or_else(Failure::report)
    }

    fn execute<W: Write>(&self, writer: &mut W) -> Result<ExitCode, Failure> {
        let color = self.color_preference();
        let done = |()| ExitCode::SUCCESS;
        match &self.command {
            Command::Report(args) => args.run(color, writer).map(done),
            Command::Duplicates(args) => args.run(color, writer).map(done),
            Command::Hotspots(args) => args.run(color, writer).map(done),
            Command::Explain(args) => args.run(color, writer).map(done),
            Command::Diff(args) => args.run(color, writer).map(done),
            Command::Lang { action } => action.run(color, writer).map(done),
            Command::Skill { action } => action.run(writer).map(done),
            Command::SelfUpdate { action } => action.run(writer),
        }
    }
}

/// Why a command failed, which decides bp's exit status.
#[derive(Debug)]
enum Failure {
    /// bp could not do what was asked, such as reading a config file or running git: exit 1.
    Failed(Error),
    /// The arguments named something that does not exist, such as an unknown `--lang`: exit 2.
    Usage(Error),
}

impl Failure {
    /// Print the error and return its exit status. A closed pipe is not a failure: that is how
    /// `bp report --json | head` ends.
    fn report(self) -> ExitCode {
        match self {
            Self::Failed(err) if err.is_broken_pipe() => ExitCode::SUCCESS,
            Self::Failed(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
            Self::Usage(err) => {
                eprintln!("error: {err}");
                ExitCode::from(2)
            }
        }
    }
}

impl From<Error> for Failure {
    fn from(err: Error) -> Self {
        Self::Failed(err)
    }
}

impl From<crate::selfupdate::SelfUpdateError> for Failure {
    fn from(err: crate::selfupdate::SelfUpdateError) -> Self {
        Self::Failed(Error::SelfUpdate(err))
    }
}

impl From<std::io::Error> for Failure {
    fn from(err: std::io::Error) -> Self {
        Self::Failed(Error::Write(err))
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

/// Value parser for a flag that takes no value: `set` when it is passed, `unset` otherwise.
fn flag<T>(set: T, unset: T) -> impl TypedValueParser<Value = T>
where
    T: Clone + Send + Sync + 'static,
{
    BoolishValueParser::new().map(move |passed| if passed { set.clone() } else { unset.clone() })
}
