use std::collections::HashSet;
use std::num::NonZeroUsize;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::ArgAction;
use clap::Parser;
use clap::Subcommand;
use clap::ValueEnum;
use clap::builder::BoolishValueParser;
use clap::builder::TypedValueParser;

use crate::error::Error;
use crate::lang::LanguageRegistry;
use crate::metrics::MetricKind;
use crate::metrics::TestInclusion;
use crate::pack::PackName;
use crate::pack::install::CacheMaintenance;
use crate::pack::install::ReinstallMode;
use crate::report::ColorPreference;
use crate::report::OutputFormat;
use crate::report::PackListScope;
use crate::report::RenderOptions;
use crate::report::ViewMode;
use crate::walk::WalkOptions;

/// Top-level command mode requested by the CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandMode {
    Analyze,
    Diff(String),
    ListLanguages,
    Lang(LangCommand),
}

/// Resolved `bp lang` subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LangCommand {
    Add {
        targets: Vec<String>,
        reinstall: ReinstallMode,
    },
    List {
        scope: PackListScope,
    },
    Remove {
        names: Vec<PackName>,
    },
    Update {
        names: Vec<PackName>,
        reinstall: ReinstallMode,
    },
    Init {
        dir: Utf8PathBuf,
        name: Option<PackName>,
    },
    Cache {
        mode: CacheMaintenance,
    },
}

const LONG_ABOUT: &str = "\
Code complexity backpressure via Tree-sitter.

bp is triage, not a score to chase: judge clarity from the code itself. Inherently algorithmic code (parsers, state machines, layout engines) legitimately scores high—leave it intact when it reads cleanly.";

const AFTER_LONG_HELP: &str = "\
Workflow:
  1. Triage hotspots (when auditing or refactoring): run `bp` or `bp --functions --top 20 [PATH]`, then read the flagged functions to separate accidental from inherent complexity.
  2. Simplify accidental complexity using the moves below.
  3. Verify as you go (after each refactor, feature, or optimization): run `bp --diff` (or `bp --diff <ref>`). Every touched function with a sharp complexity jump is either simplified or surfaced to the user with the tradeoff.

Refactoring moves:
  - Flatten nesting with guard clauses and early returns; a higher `exits` count is expected and healthy.
  - Collapse branching state into enums, unions, or structs with exhaustive `match`/`switch` dispatch.
  - Use declarative pipelines (`filter`, `map`, iterators) for collection transforms.
  - Extract a cohesive sub-operation at `nesting >= 4` or high cognitive complexity; leave clear linear code inline.";

#[derive(Debug, Parser)]
#[command(
    name = "bp",
    version,
    about = "Code complexity backpressure via Tree-sitter",
    long_about = LONG_ABOUT,
    after_long_help = AFTER_LONG_HELP,
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Subcommands>,

    /// Files or directories to analyze (defaults to current directory).
    #[arg(value_name = "PATH")]
    paths: Vec<Utf8PathBuf>,

    /// Path to a backpressure TOML config defining external languages.
    #[arg(long, value_name = "FILE")]
    config: Option<Utf8PathBuf>,

    /// List all active installed packs and configured languages and exit.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "list_languages",
        value_parser = flag(CommandMode::ListLanguages, CommandMode::Analyze)
    )]
    list_languages: CommandMode,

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
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "files",
        conflicts_with = "functions",
        value_parser = flag(ViewMode::Files, ViewMode::Overview)
    )]
    files: ViewMode,

    /// Show per-function complexity details.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "functions",
        conflicts_with = "files",
        value_parser = flag(ViewMode::Functions, ViewMode::Overview)
    )]
    functions: ViewMode,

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

    /// Number of threads used to analyze files (default: chosen from available CPU cores).
    #[arg(short = 'j', long, value_name = "N")]
    threads: Option<NonZeroUsize>,

    /// Include test functions in complexity calculations.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "include_tests",
        value_parser = flag(TestInclusion::Include, TestInclusion::Exclude)
    )]
    include_tests: TestInclusion,

    /// Control ANSI color output.
    #[arg(long, global = true, value_enum, default_value_t = ColorArg::Auto)]
    color: ColorArg,

    /// Output machine-readable JSON.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "json",
        value_parser = flag(OutputFormat::Json, OutputFormat::Text)
    )]
    json: OutputFormat,
}

#[derive(Debug, Subcommand)]
// clap's `#[derive(Subcommand)]` requires an enum for top-level subcommands.
// ast-grep-ignore: rust-no-single-member-enum
enum Subcommands {
    /// Manage language packs (`add`, `list`, `remove`, `update`, `init`, `cache`).
    Lang {
        #[command(subcommand)]
        action: LangSubcommand,
    },
}

#[derive(Debug, Subcommand)]
enum LangSubcommand {
    /// Install one or more language packs by catalog name, local path, or git URL.
    Add {
        #[arg(required = true, value_name = "PACK")]
        targets: Vec<String>,
        /// Rebuild and reinstall even if the pack is already up to date.
        #[arg(
            long,
            alias = "force",
            action = ArgAction::SetTrue,
            overrides_with = "reinstall",
            value_parser = flag(ReinstallMode::Force, ReinstallMode::IfNeeded)
        )]
        reinstall: ReinstallMode,
    },
    /// List installed language packs (or `--available` catalog packs).
    List {
        /// Show all packs available in the official catalog.
        #[arg(
            long,
            action = ArgAction::SetTrue,
            overrides_with = "available",
            value_parser = flag(PackListScope::Available, PackListScope::Installed)
        )]
        available: PackListScope,
    },
    /// Remove one or more installed language packs.
    Remove {
        #[arg(required = true, value_name = "NAME")]
        names: Vec<PackName>,
    },
    /// Update installed language packs (all if none specified).
    Update {
        #[arg(value_name = "NAME")]
        names: Vec<PackName>,
        /// Rebuild and reinstall even if packs match the latest manifest.
        #[arg(
            long,
            alias = "force",
            action = ArgAction::SetTrue,
            overrides_with = "reinstall",
            value_parser = flag(ReinstallMode::Force, ReinstallMode::IfNeeded)
        )]
        reinstall: ReinstallMode,
    },
    /// Scaffold a starter language pack directory (`pack.toml` + `.scm` query).
    Init {
        /// Directory to create the pack in.
        #[arg(value_name = "DIR")]
        dir: Utf8PathBuf,
        /// Pack name (defaults to directory name).
        #[arg(long, value_name = "NAME")]
        name: Option<PackName>,
    },
    /// Maintain the git grammar cache (`clean`, `prune`).
    Cache {
        #[command(subcommand)]
        action: CacheSubcommand,
    },
}

#[derive(Debug, Subcommand)]
enum CacheSubcommand {
    /// Remove all cached grammar repositories and checkouts.
    Clean,
    /// Remove obsolete cache buckets while keeping the active git cache.
    Prune,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SortKey {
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

impl Cli {
    /// Determine which top-level command mode was requested.
    #[must_use]
    pub fn command_mode(&self) -> CommandMode {
        if let Some(Subcommands::Lang { action }) = &self.command {
            let lang_cmd = match action {
                LangSubcommand::Add { targets, reinstall } => LangCommand::Add {
                    targets: targets.clone(),
                    reinstall: *reinstall,
                },
                LangSubcommand::List { available } => LangCommand::List { scope: *available },
                LangSubcommand::Remove { names } => LangCommand::Remove {
                    names: names.clone(),
                },
                LangSubcommand::Update { names, reinstall } => LangCommand::Update {
                    names: names.clone(),
                    reinstall: *reinstall,
                },
                LangSubcommand::Init { dir, name } => LangCommand::Init {
                    dir: dir.clone(),
                    name: name.clone(),
                },
                LangSubcommand::Cache { action } => LangCommand::Cache {
                    mode: match action {
                        CacheSubcommand::Clean => CacheMaintenance::Clean,
                        CacheSubcommand::Prune => CacheMaintenance::Prune,
                    },
                },
            };
            return CommandMode::Lang(lang_cmd);
        }

        // `--diff` conflicts with `--list-languages`, so at most one of them is set.
        match &self.diff {
            Some(base_ref) => CommandMode::Diff(base_ref.clone()),
            None => self.list_languages.clone(),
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
    pub fn walk_options(&self, registry: &LanguageRegistry) -> Result<WalkOptions, Error> {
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

        let options = WalkOptions::new(selected, self.include_tests).with_globs(globs);
        Ok(match self.threads {
            Some(threads) => options.with_threads(threads),
            None => options,
        })
    }

    /// Build output rendering options.
    #[must_use]
    pub fn render_options(&self) -> RenderOptions {
        // `--files` and `--functions` conflict, so at most one of them is not the overview.
        let view = if self.functions == ViewMode::Functions {
            self.functions
        } else {
            self.files
        };
        RenderOptions::new(
            view,
            self.json,
            self.sort.into(),
            self.top,
            self.include_tests,
        )
        .with_color(self.color.into())
    }
}
