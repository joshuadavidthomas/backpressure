//! `bp lang`: install, list, update, and scaffold language packs.

use std::io::Write;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::ArgAction;
use clap::Subcommand;

use super::Failure;
use super::flag;
use crate::config::load_config;
use crate::error::Error;
use crate::error::InvalidPackNameReason;
use crate::pack::Catalog;
use crate::pack::CatalogPack;
use crate::pack::PackName;
use crate::pack::PackSource;
use crate::pack::cache_dir;
use crate::pack::inspect_installed_packs;
use crate::pack::install::CacheMaintenance;
use crate::pack::install::InstallAction;
use crate::pack::install::InstalledPack;
use crate::pack::install::ReinstallMode;
use crate::pack::install::init_pack;
use crate::pack::install::install_packs_parallel;
use crate::pack::install::maintain_cache;
use crate::pack::install::remove_pack;
use crate::pack::install::update_packs;
use crate::pack::packs_dir;
use crate::render;
use crate::render::ColorPreference;
use crate::render::PackListScope;

const ADD_AFTER_LONG_HELP: &str = "\
Official packs come from the backpressure repository at the release or commit this bp was built from, so they always match this version of bp (`bp --version` names the commit when it is not a release). Installing fetches the pack with git and compiles its grammar with the first C compiler that builds for bp's architecture: CC, then cc, clang, gcc, or zig cc. CC may include arguments, such as `zig cc`; analysis runs afterwards stay offline.

--path and --git install a pack from a directory or git repository instead. Setting BP_LANG_REGISTRY to a directory or git URL makes official pack names install from there; a git URL is read at its default branch.

Examples:
  bp lang add rust typescript
  bp lang add --path ./my-lang
  bp lang add --git https://github.com/me/my-lang-pack
  bp lang add --reinstall python";

const LIST_AFTER_LONG_HELP: &str = "\
Views:
  (default)    Installed packs: pack, version, extensions, and source.
  --available  Every official pack: pack, status (installed, available, or corrupt), extensions, and description.
  --active     Every language active here: language, origin (pack, or config for one defined in `.bp.toml` or --config), display name, and extensions.

Source:
  catalog:<name>@<ref>  An official pack, fetched at <ref>: the release tag or commit of the bp that installed it. `bp lang update` reinstalls only packs that changed, so an unchanged pack keeps the ref it was installed at; `bp lang update --reinstall` fetches every official pack again at this bp's ref.
  catalog:<name>        An official pack installed by a bp that didn't record the ref, or from BP_LANG_REGISTRY.
  path:<dir>            Installed with --path.
  git:<url>             Installed with --git.
  local                 A pack directory with no install receipt, such as one copied in by hand.

A pack that can't be read is listed as corrupt, with its path, followed by a warning naming the commands to reinstall or remove it.

Examples:
  bp lang list
  bp lang list --available
  bp lang list --active --config ./bp.toml";

const UPDATE_AFTER_LONG_HELP: &str = "\
Reinstalls each pack from where it was installed: official packs from the release or commit this bp was built from, --path packs from their directory, and --git packs from their repository. After upgrading bp, run it to get the packs that match the new version.

A pack whose manifest, query, and grammar are unchanged is skipped; --reinstall rebuilds it anyway. Each reinstalled pack's line ends with why, such as `(query for rust changed)` or `(reinstall requested)`.

Examples:
  bp lang update
  bp lang update rust python
  bp lang update --reinstall";

const INIT_AFTER_LONG_HELP: &str = "\
Writes two files into DIR: `pack.toml`, the manifest, and `<name>.scm`, the Tree-sitter query that marks the nodes bp measures. Edit both, then install the pack with `bp lang add --path DIR`, which compiles the grammar and checks the query.

pack.toml:
  [pack] format    The pack format the manifest and query are written for. bp refuses a pack whose format is newer than it understands, and says to upgrade bp. Keep the value the scaffold writes.
  [pack] version   The pack's own version. Change it when you change the pack; `bp lang update` reinstalls a pack whose manifest or query changed.
  [pack] requires  Optional list of official pack names installed alongside this pack (for languages using injections, such as `svelte` requiring `javascript` and `typescript`).
  [languages.<slug>]  One table per language: its extensions, aliases, query file, and grammar (a prebuilt shared library, or a grammar repository and rev to compile).

Query captures:
  @function, @function.name   A function and its name.
  @lambda                     An anonymous function. Exits inside it end the lambda, not the enclosing function.
  @block                      A block that nests like @lambda, but whose exits end the enclosing function (a Ruby block passed to a method).
  @branch.if, @branch.elif, @branch.else
  @branch.switch, @branch.arm, @branch.arm.default
  @branch.ternary, @branch.catch
  @loop                       Any loop.
  @logical.and, @logical.or   Boolean operators.
  @exit                       return, throw, and other early exits.
  @jump.labeled               break or continue to a label.
  @role.marker                Keyword or operator token that locates the role matched in the same pattern for `explain` and duplication (pair with `#set! role.wrap \"true\"` when a role wraps another construct on the same node).
  @comment                    Comments.
  @injection.content          Node range to re-parse with an embedded language (set via @injection.language or `#set! injection.language \"...\"`).
  @injection.language         Node whose text names the embedded language (resolved by slug or alias).
A capture whose name starts with `_` is a helper (for example, one a predicate tests) and is ignored. Any other name is an error when the pack is installed.

Examples:
  bp lang init ./my-lang
  bp lang init ./grammars/forma --name forma
  bp lang add --path ./my-lang";

/// `bp lang` subcommand.
#[derive(Debug, Subcommand)]
pub enum LangCommand {
    /// Install official language packs by name, or a pack from a local directory or git repository.
    #[command(after_long_help = ADD_AFTER_LONG_HELP)]
    Add {
        /// Official pack names or aliases (see `bp lang list --available`).
        #[arg(
            value_name = "NAME",
            value_parser = parse_catalog_pack,
            required_unless_present_any = ["paths", "git"]
        )]
        names: Vec<PackName>,
        /// Install a pack from a local directory containing `pack.toml`; repeatable.
        #[arg(long = "path", value_name = "DIR")]
        paths: Vec<Utf8PathBuf>,
        /// Install a pack from a git repository URL; repeatable.
        #[arg(long, value_name = "URL")]
        git: Vec<String>,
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
    /// List installed language packs (`--available` catalog packs, or `--active` languages).
    #[command(after_long_help = LIST_AFTER_LONG_HELP)]
    List {
        /// Show all packs available in the official catalog.
        #[arg(
            long,
            action = ArgAction::SetTrue,
            overrides_with = "available",
            conflicts_with = "active",
            value_parser = flag(ListScope::Available, ListScope::Installed)
        )]
        available: ListScope,
        /// Show every language active here, including ones defined in `.bp.toml` or `--config`.
        #[arg(
            long,
            action = ArgAction::SetTrue,
            overrides_with = "active",
            value_parser = flag(ListScope::Active, ListScope::Installed)
        )]
        active: ListScope,
        /// Path to a backpressure TOML config defining external languages.
        #[arg(long, value_name = "FILE", requires = "active")]
        config: Option<Utf8PathBuf>,
    },
    /// Remove one or more installed language packs.
    Remove {
        #[arg(required = true, value_name = "NAME")]
        names: Vec<PackName>,
    },
    /// Update installed language packs (all if none specified).
    #[command(after_long_help = UPDATE_AFTER_LONG_HELP)]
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
    #[command(after_long_help = INIT_AFTER_LONG_HELP)]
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
        action: CacheCommand,
    },
}

/// `bp lang cache` subcommand.
#[derive(Debug, Clone, Copy, Subcommand)]
pub enum CacheCommand {
    /// Remove all cached grammar repositories and checkouts.
    Clean,
    /// Remove obsolete cache buckets while keeping the active git cache.
    Prune,
}

/// What `bp lang list` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListScope {
    Installed,
    Available,
    Active,
}

/// Value parser for an official pack name or alias, resolved to the pack's canonical name.
fn parse_catalog_pack(name: &str) -> Result<PackName, Error> {
    if let Some(pack) = Catalog::embedded().find(name) {
        return PackName::new(pack.name());
    }
    let flag = if name.contains("://") || name.starts_with("git@") {
        Some("--git")
    } else if name.contains(['/', '\\']) || name.starts_with('.') {
        Some("--path")
    } else {
        None
    };
    let name = name.to_owned();
    Err(match flag {
        Some(flag) => Error::PackNameIsSource { name, flag },
        None => Error::UnknownPack { name },
    })
}

impl LangCommand {
    pub(super) fn run<W: Write>(
        &self,
        color: ColorPreference,
        writer: &mut W,
    ) -> Result<(), Failure> {
        match self {
            Self::Add {
                names,
                paths,
                git,
                reinstall,
            } => {
                let expanded = expand_required_catalog_packs(names);
                let sources: Vec<PackSource> = expanded
                    .into_iter()
                    .map(PackSource::Catalog)
                    .chain(paths.iter().cloned().map(PackSource::Path))
                    .chain(git.iter().cloned().map(PackSource::Git))
                    .collect();
                let installed = install_packs_parallel(&packs_dir()?, &sources, *reinstall)?;
                write_pack_outcomes(writer, &installed, "Installed")
            }
            // `--available` conflicts with `--active`, so at most one of them is not `Installed`.
            Self::List {
                available,
                active,
                config,
            } => match (*available, *active) {
                (_, ListScope::Active) => list_active(config.as_deref(), color, writer),
                (ListScope::Available, _) => list_packs(PackListScope::Available, color, writer),
                _ => list_packs(PackListScope::Installed, color, writer),
            },
            Self::Remove { names } => remove(names, writer),
            Self::Update { names, reinstall } => update(names, *reinstall, writer),
            Self::Init { dir, name } => init(dir, name.as_ref(), writer),
            Self::Cache { action } => cache(*action, writer),
        }
    }
}

fn expand_required_catalog_packs(names: &[PackName]) -> Vec<PackName> {
    let catalog = Catalog::embedded();
    let mut expanded = Vec::with_capacity(names.len());
    let mut seen = std::collections::HashSet::new();
    let mut queue: std::collections::VecDeque<PackName> = names.iter().cloned().collect();
    while let Some(name) = queue.pop_front() {
        if !seen.insert(name.as_str().to_owned()) {
            continue;
        }
        let deps = catalog
            .find(name.as_str())
            .into_iter()
            .flat_map(CatalogPack::requires)
            .filter_map(|dep| PackName::new(dep).ok());
        queue.extend(deps);
        expanded.push(name);
    }
    expanded
}

fn list_active<W: Write>(
    config: Option<&Utf8Path>,
    color: ColorPreference,
    writer: &mut W,
) -> Result<(), Failure> {
    let loaded = load_config(Utf8Path::new("."), config)?;
    Ok(render::languages(loaded.registry(), color, writer)?)
}

fn remove<W: Write>(names: &[PackName], writer: &mut W) -> Result<(), Failure> {
    let root = packs_dir()?;
    for name in names {
        let removed = remove_pack(&root, name)?;
        writeln!(writer, "Removed pack `{name}` ({removed})")?;
    }
    Ok(())
}

fn update<W: Write>(
    names: &[PackName],
    reinstall: ReinstallMode,
    writer: &mut W,
) -> Result<(), Failure> {
    let updated = update_packs(&packs_dir()?, names, reinstall)?;
    if updated.is_empty() {
        writeln!(writer, "No language packs installed.")?;
        return Ok(());
    }
    write_pack_outcomes(writer, &updated, "Updated")
}

fn init<W: Write>(dir: &Utf8Path, name: Option<&PackName>, writer: &mut W) -> Result<(), Failure> {
    let pack_name = if let Some(explicit) = name {
        explicit.clone()
    } else {
        let dir_name = dir.file_name().ok_or_else(|| Error::InvalidPackName {
            name: dir.to_string(),
            reason: InvalidPackNameReason::MissingDirName,
        })?;
        PackName::new(dir_name)?
    };
    let manifest = init_pack(dir, &pack_name)?;
    writeln!(
        writer,
        "Initialized language pack `{pack_name}` at {manifest}"
    )?;
    Ok(())
}

fn cache<W: Write>(action: CacheCommand, writer: &mut W) -> Result<(), Failure> {
    let (mode, verb) = match action {
        CacheCommand::Clean => (CacheMaintenance::Clean, "Cleaned"),
        CacheCommand::Prune => (CacheMaintenance::Prune, "Pruned"),
    };
    let root = cache_dir()?;
    let removed = maintain_cache(&root, mode)?.removed_entries();
    let noun = if removed == 1 { "entry" } else { "entries" };
    writeln!(writer, "{verb} {removed} cache {noun} in {root}")?;
    Ok(())
}

fn list_packs<W: Write>(
    scope: PackListScope,
    color: ColorPreference,
    writer: &mut W,
) -> Result<(), Failure> {
    let entries = inspect_installed_packs(&packs_dir()?)?;
    Ok(render::pack_list(&entries, scope, color, writer)?)
}

fn write_pack_outcomes<W: Write>(
    writer: &mut W,
    packs: &[InstalledPack],
    verb: &str,
) -> Result<(), Failure> {
    for pack in packs {
        let langs = pack.languages().join(", ");
        let reason = match pack.action() {
            InstallAction::AlreadyUpToDate => {
                writeln!(
                    writer,
                    "Pack `{}` v{} ({langs}) is already up to date",
                    pack.name(),
                    pack.version()
                )?;
                continue;
            }
            InstallAction::Installed => String::new(),
            InstallAction::Reinstalled(reason) => format!(" ({reason})"),
        };
        writeln!(
            writer,
            "{verb} pack `{}` v{} ({langs}) -> {}{reason}",
            pack.name(),
            pack.version(),
            pack.dest()
        )?;
    }
    Ok(())
}
