use std::collections::HashSet;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::ArgAction;
use clap::Parser;
use clap::Subcommand;
use clap::ValueEnum;

use crate::lang::LanguageRegistry;
use crate::metrics::MetricKind;
use crate::metrics::TestInclusion;
use crate::pack::LangDownloads;
use crate::pack::git::Connectivity;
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
        names: Vec<String>,
    },
    Update {
        names: Vec<String>,
        reinstall: ReinstallMode,
    },
    Init {
        dir: Utf8PathBuf,
        name: Option<String>,
    },
    Cache {
        mode: CacheMaintenance,
    },
}

/// Anti-slop code quality backpressure for coding agents.
#[derive(Debug, Parser)]
#[command(name = "bp", version, about)]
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

    /// Automatically install missing official language packs detected during analysis.
    #[arg(long, action = ArgAction::Count)]
    auto_install: u8,

    /// Disable network access for git fetches and pack downloads.
    #[arg(long, global = true, action = ArgAction::Count)]
    offline: u8,

    /// Control ANSI color output.
    #[arg(long, global = true, value_enum, default_value_t = ColorArg::Auto)]
    color: ColorArg,

    /// Output machine-readable JSON.
    #[arg(long, action = ArgAction::Count)]
    json: u8,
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
        #[arg(long, alias = "force", action = ArgAction::Count)]
        reinstall: u8,
    },
    /// List installed language packs (or `--available` catalog packs).
    List {
        /// Show all packs available in the official catalog.
        #[arg(long, action = ArgAction::Count)]
        available: u8,
    },
    /// Remove one or more installed language packs.
    Remove {
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
    },
    /// Update installed language packs (all if none specified).
    Update {
        #[arg(value_name = "NAME")]
        names: Vec<String>,
        /// Rebuild and reinstall even if packs match the latest manifest.
        #[arg(long, alias = "force", action = ArgAction::Count)]
        reinstall: u8,
    },
    /// Scaffold a starter language pack directory (`pack.toml` + `.scm` query).
    Init {
        /// Directory to create the pack in.
        #[arg(value_name = "DIR")]
        dir: Utf8PathBuf,
        /// Pack name (defaults to directory name).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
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
    /// Determine which top-level command mode was requested.
    #[must_use]
    pub fn command_mode(&self) -> CommandMode {
        if let Some(Subcommands::Lang { action }) = &self.command {
            let lang_cmd = match action {
                LangSubcommand::Add { targets, reinstall } => LangCommand::Add {
                    targets: targets.clone(),
                    reinstall: if *reinstall > 0 {
                        ReinstallMode::Force
                    } else {
                        ReinstallMode::IfNeeded
                    },
                },
                LangSubcommand::List { available } => LangCommand::List {
                    scope: if *available > 0 {
                        PackListScope::Available
                    } else {
                        PackListScope::Installed
                    },
                },
                LangSubcommand::Remove { names } => LangCommand::Remove {
                    names: names.clone(),
                },
                LangSubcommand::Update { names, reinstall } => LangCommand::Update {
                    names: names.clone(),
                    reinstall: if *reinstall > 0 {
                        ReinstallMode::Force
                    } else {
                        ReinstallMode::IfNeeded
                    },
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

    /// Requested network connectivity policy (`--offline`).
    #[must_use]
    pub const fn connectivity(&self) -> Connectivity {
        if self.offline > 0 {
            Connectivity::Offline
        } else {
            Connectivity::Online
        }
    }

    /// Resolve effective language pack download policy (`--auto-install` overrides config/env).
    #[must_use]
    pub const fn resolve_downloads(&self, configured: LangDownloads) -> LangDownloads {
        if self.auto_install > 0 {
            LangDownloads::Automatic
        } else {
            configured
        }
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
                return if supported.is_empty() {
                    Err(format!(
                        "unknown language `{name}` (no language packs installed — run `bp lang add {name}`)"
                    ))
                } else {
                    Err(format!(
                        "unknown language `{name}` (installed: {supported}; try `bp lang add {name}`)"
                    ))
                };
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
