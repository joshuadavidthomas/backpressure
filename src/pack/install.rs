use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fmt;
use std::process::Command;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use rayon::prelude::*;
use tempfile::TempDir;
use tree_sitter::Query;

use crate::error::BatchPackFailure;
use crate::error::Error;
use crate::fs::LockMode;
use crate::fs::LockedFile;
use crate::fs::ensure_cachedir_tag;
use crate::fs::ensure_gitignore;
use crate::fs::rename_with_retry;
use crate::fs::rm_pack_dir;
use crate::fs::rm_rf;
use crate::fs::write_atomic;
use crate::lang::LanguageSlug;
use crate::lang::load_grammar;
use crate::pack::CURRENT_RECEIPT_SCHEMA;
use crate::pack::GrammarBuildSpec;
use crate::pack::INSTALL_META_FILE;
use crate::pack::InstallMetadata;
use crate::pack::InstalledLanguageRecord;
use crate::pack::InstalledPackSummary;
use crate::pack::OFFICIAL_PACK_REF;
use crate::pack::OFFICIAL_REGISTRY_REPO;
use crate::pack::OFFICIAL_REGISTRY_SUBDIR;
use crate::pack::PACK_MANIFEST_FILE;
use crate::pack::PACK_REGISTRY_ENV;
use crate::pack::PackGrammarSource;
use crate::pack::PackManifest;
use crate::pack::PackName;
use crate::pack::PackSource;
use crate::pack::SUPPORTED_PACK_FORMAT;
use crate::pack::cache_dir;
use crate::pack::git::GIT_CACHE_BUCKET;
use crate::pack::git::canonicalize_repo_url;
use crate::pack::git::fetch_and_checkout_cached;
use crate::pack::git::run_git_capture;
use crate::pack::git::sha256_hex;
use crate::pack::git::short_sha256;
use crate::pack::git::sparse_fetch_pack;
use crate::pack::host_target;
use crate::pack::list_installed_packs;
use crate::pack::shared_lib_filename;
use crate::query::CaptureKind;

/// Whether to skip reinstalling packs whose receipt matches the target manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReinstallMode {
    IfNeeded,
    Force,
}

/// Whether a pack was installed, reinstalled over an earlier copy, or skipped as up to date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallAction {
    Installed,
    Reinstalled(ReinstallReason),
    AlreadyUpToDate,
}

/// Why an installed pack was rebuilt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReinstallReason {
    /// `--reinstall` rebuilt it regardless of its state.
    Requested,
    /// The installed copy no longer matches its source.
    Stale(StaleReason),
}

impl fmt::Display for ReinstallReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Requested => f.write_str("reinstall requested"),
            Self::Stale(reason) => reason.fmt(f),
        }
    }
}

/// The first difference found between an installed pack and the source it installs from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaleReason {
    /// The receipt is unreadable, from another receipt schema, target, or ABI, or names a
    /// grammar library that is gone.
    IncompatibleReceipt,
    PackVersion {
        installed: String,
        source: String,
    },
    ManifestChanged,
    LanguagesChanged,
    LanguageAdded(LanguageSlug),
    QueryChanged(LanguageSlug),
    GrammarChanged(LanguageSlug),
    /// Local prebuilt binaries may be recompiled in place without a version change.
    PrebuiltGrammar(LanguageSlug),
}

impl fmt::Display for StaleReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IncompatibleReceipt => {
                f.write_str("installed copy is incomplete or from an incompatible bp")
            }
            Self::PackVersion { installed, source } => {
                write!(f, "pack version {installed} -> {source}")
            }
            Self::ManifestChanged => write!(f, "{PACK_MANIFEST_FILE} changed"),
            Self::LanguagesChanged => f.write_str("languages changed"),
            Self::LanguageAdded(slug) => write!(f, "language {slug} added"),
            Self::QueryChanged(slug) => write!(f, "query for {slug} changed"),
            Self::GrammarChanged(slug) => write!(f, "grammar for {slug} changed"),
            Self::PrebuiltGrammar(slug) => {
                write!(f, "prebuilt grammar for {slug} always reinstalls")
            }
        }
    }
}

/// Summary returned after installing or updating a language pack.
#[derive(Debug, Clone)]
pub struct InstalledPack {
    name: PackName,
    version: String,
    languages: Vec<LanguageSlug>,
    dest: Utf8PathBuf,
    action: InstallAction,
}

impl InstalledPack {
    #[must_use]
    pub const fn name(&self) -> &PackName {
        &self.name
    }

    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    #[must_use]
    pub fn languages(&self) -> &[LanguageSlug] {
        &self.languages
    }

    #[must_use]
    pub fn dest(&self) -> &Utf8Path {
        &self.dest
    }

    #[must_use]
    pub const fn action(&self) -> &InstallAction {
        &self.action
    }
}

/// Cache maintenance mode for `bp lang cache`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheMaintenance {
    /// Remove obsolete versioned buckets (e.g. old `git-vN`) while keeping the active cache.
    Prune,
    /// Remove all cached grammar repos and checkouts while preserving `.lock` and `CACHEDIR.TAG`.
    Clean,
}

/// Summary returned by `bp lang cache clean|prune`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheMaintenanceReport(usize);

impl CacheMaintenanceReport {
    #[must_use]
    pub const fn removed_entries(self) -> usize {
        self.0
    }
}

/// Install a single language pack idempotently (skipping rebuild if already up to date).
pub fn install_pack(packs_root: &Utf8Path, source: PackSource) -> Result<InstalledPack, Error> {
    install_from_source(packs_root, source, ReinstallMode::IfNeeded)
}

fn install_from_source(
    packs_root: &Utf8Path,
    source: PackSource,
    reinstall: ReinstallMode,
) -> Result<InstalledPack, Error> {
    let fetch_tmp = tempfile::tempdir().map_err(|err| Error::Fs {
        path: packs_root.to_owned(),
        source: err,
    })?;
    let fetch_root = utf8_temp_path(&fetch_tmp)?;

    // Receipts record the canonical directory so `bp lang update` works from any directory.
    let source = match source {
        PackSource::Path(dir) => PackSource::Path(canonicalize_dir(&dir)?),
        source @ (PackSource::Catalog(_) | PackSource::Git(_)) => source,
    };
    let fetched = match &source {
        PackSource::Path(dir) => FetchedPack::unpinned(dir.clone()),
        PackSource::Git(url) => {
            let clone_dir = fetch_root.join("pack-repo");
            let _ = run_git_capture(
                None,
                &["clone", "--depth", "1", url.as_str(), clone_dir.as_str()],
                Some(url.as_str()),
            )?;
            FetchedPack::unpinned(clone_dir)
        }
        PackSource::Catalog(name) => fetch_catalog_pack(name.as_str(), &fetch_root)?,
    };

    install_from_source_dir(packs_root, &fetched, source, reinstall)
}

/// Install multiple language packs concurrently, collecting and sorting any per-target failures.
pub fn install_packs_parallel(
    packs_root: &Utf8Path,
    sources: &[PackSource],
    reinstall: ReinstallMode,
) -> Result<Vec<InstalledPack>, Error> {
    let mut unique: Vec<&PackSource> = Vec::with_capacity(sources.len());
    for source in sources {
        if !unique.contains(&source) {
            unique.push(source);
        }
    }

    let outcomes: Vec<(String, Result<InstalledPack, Error>)> = unique
        .par_iter()
        .map(|source| {
            let label = match source {
                PackSource::Catalog(name) => name.to_string(),
                PackSource::Path(dir) => dir.to_string(),
                PackSource::Git(url) => url.clone(),
            };
            (
                label,
                install_from_source(packs_root, (*source).clone(), reinstall),
            )
        })
        .collect();

    collect_batch_outcomes(outcomes)
}

/// Remove an installed (or broken/dangling) language pack by name.
pub fn remove_pack(packs_root: &Utf8Path, name: &PackName) -> Result<Utf8PathBuf, Error> {
    let lock_path = packs_root.join(".locks").join(format!("{name}.lock"));
    let _pack_lock = LockedFile::acquire(&lock_path, LockMode::Exclusive, name.as_str())?;

    let target = packs_root.join(name.as_str());
    if !target.exists() {
        return Err(Error::PackNotInstalled { name: name.clone() });
    }
    rm_pack_dir(&target, INSTALL_META_FILE)?;
    Ok(target)
}

/// Update one or more installed packs in parallel (or all installed packs when `names` is empty).
pub fn update_packs(
    packs_root: &Utf8Path,
    names: &[PackName],
    reinstall: ReinstallMode,
) -> Result<Vec<InstalledPack>, Error> {
    let installed = list_installed_packs(packs_root)?;
    let selected: Vec<&InstalledPackSummary> = if names.is_empty() {
        installed.iter().collect()
    } else {
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let found = installed
                .iter()
                .find(|pack| pack.name() == name)
                .ok_or_else(|| Error::PackNotInstalled { name: name.clone() })?;
            out.push(found);
        }
        out
    };

    let outcomes: Vec<(String, Result<InstalledPack, Error>)> = selected
        .par_iter()
        .map(|pack| {
            // A pack without an install receipt was copied in by hand; update it from the catalog.
            let source = pack
                .source()
                .cloned()
                .unwrap_or_else(|| PackSource::Catalog(pack.name().clone()));
            (
                pack.name().to_string(),
                install_from_source(packs_root, source, reinstall),
            )
        })
        .collect();

    collect_batch_outcomes(outcomes)
}

/// Clean or prune `<cache_dir>` under an exclusive root lock while preserving `.lock`,
/// `CACHEDIR.TAG`, and `.gitignore`.
pub fn maintain_cache(
    cache_root: &Utf8Path,
    mode: CacheMaintenance,
) -> Result<CacheMaintenanceReport, Error> {
    if !cache_root.is_dir() {
        return Ok(CacheMaintenanceReport(0));
    }

    let lock_path = cache_root.join(".lock");
    let _cache_lock = LockedFile::acquire(&lock_path, LockMode::Exclusive, "cache")?;

    let entries = std::fs::read_dir(cache_root).map_err(|err| Error::Fs {
        path: cache_root.to_owned(),
        source: err,
    })?;

    let mut removed_entries = 0usize;
    for entry_res in entries {
        let entry = entry_res.map_err(|err| Error::Fs {
            path: cache_root.to_owned(),
            source: err,
        })?;
        let Ok(path) = Utf8PathBuf::from_path_buf(entry.path()) else {
            continue;
        };
        let Some(file_name) = path.file_name() else {
            continue;
        };
        if matches!(file_name, ".lock" | "CACHEDIR.TAG" | ".gitignore") {
            continue;
        }
        let should_remove = match mode {
            CacheMaintenance::Clean => true,
            CacheMaintenance::Prune => file_name != GIT_CACHE_BUCKET,
        };
        if should_remove {
            rm_rf(&path)?;
            removed_entries += 1;
        }
    }

    ensure_cachedir_tag(cache_root);
    ensure_gitignore(cache_root);

    Ok(CacheMaintenanceReport(removed_entries))
}

/// Scaffold a starter `pack.toml` and `<name>.scm` in `target_dir`.
pub fn init_pack(target_dir: &Utf8Path, name: &PackName) -> Result<Utf8PathBuf, Error> {
    let normalized = name.as_str();

    std::fs::create_dir_all(target_dir).map_err(|err| Error::Fs {
        path: target_dir.to_owned(),
        source: err,
    })?;

    let ident = normalized.replace('-', "_");
    let query_file = format!("{normalized}.scm");
    let manifest_path = target_dir.join(PACK_MANIFEST_FILE);
    let query_path = target_dir.join(&query_file);

    let manifest_body = format!(
        r#"[pack]
name = "{normalized}"
version = "0.1.0"
# Pack format this manifest and its query are written for; bp refuses formats it doesn't know.
format = {format}
description = "{normalized} complexity metrics"

[languages.{normalized}]
name = "{display}"
extensions = ["{normalized}"]
aliases = []
query = "{query_file}"
symbol = "tree_sitter_{ident}"

# Either point to a prebuilt shared library:
# grammar = "lib/libtree_sitter_{ident}.dylib"
# Or build from a Tree-sitter grammar repository on `bp lang add`:
[languages.{normalized}.grammar]
repo = "https://github.com/tree-sitter/tree-sitter-{normalized}"
rev = "main"
path = "src"
"#,
        display = capitalize(normalized),
        format = SUPPORTED_PACK_FORMAT,
    );

    let query_body = format!(
        r"; Tree-sitter metrics query for {normalized}.
; Map your grammar's CST nodes to backpressure's capture vocabulary:
;   @function, @function.name, @lambda, @block
;   @branch.if, @branch.elif, @branch.else
;   @branch.switch, @branch.arm, @branch.arm.default
;   @branch.ternary, @branch.catch
;   @loop, @logical.and, @logical.or
;   @exit, @jump.labeled, @role.marker, @comment
; Any other capture name is an error unless it starts with `_` (a helper for predicates).

; Example:
; (function_item name: (identifier) @function.name) @function
; (if_expression) @branch.if
; (for_expression) @loop
; (return_expression) @exit
; (line_comment) @comment
"
    );

    write_atomic(&manifest_path, manifest_body.as_bytes())?;
    write_atomic(&query_path, query_body.as_bytes())?;

    Ok(manifest_path)
}

fn collect_batch_outcomes(
    outcomes: Vec<(String, Result<InstalledPack, Error>)>,
) -> Result<Vec<InstalledPack>, Error> {
    let mut installed = Vec::new();
    let mut failures = Vec::new();
    for (target, res) in outcomes {
        match res {
            Ok(pack) => installed.push(pack),
            Err(err) => failures.push(BatchPackFailure::new(target, err)),
        }
    }
    if failures.is_empty() {
        return Ok(installed);
    }
    failures.sort_by(|a, b| a.target().cmp(b.target()));
    Err(Error::BatchPack { failures })
}

fn receipt_is_compatible(pack_dir: &Utf8Path, receipt: &InstallMetadata) -> bool {
    if receipt.schema_version() != CURRENT_RECEIPT_SCHEMA {
        return false;
    }
    if receipt.target() != host_target() {
        return false;
    }
    let abi = receipt.abi_version();
    if !(tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION)
        .contains(&abi)
    {
        return false;
    }
    !receipt.languages().is_empty()
        && receipt
            .languages()
            .values()
            .all(|rec| pack_dir.join(rec.library()).is_file())
}

/// What installing `source_dir` over `dest` does: a fresh install, nothing, or a reinstall
/// and why.
fn planned_action(
    dest: &Utf8Path,
    source_dir: &Utf8Path,
    manifest: &PackManifest,
    reinstall: ReinstallMode,
) -> InstallAction {
    let receipt_path = dest.join(INSTALL_META_FILE);
    if !receipt_path.is_file() {
        return InstallAction::Installed;
    }
    if reinstall == ReinstallMode::Force {
        return InstallAction::Reinstalled(ReinstallReason::Requested);
    }
    let stale = InstallMetadata::load(&receipt_path)
        .map_or(Some(StaleReason::IncompatibleReceipt), |receipt| {
            stale_reason(dest, source_dir, manifest, &receipt)
        });
    stale.map_or(InstallAction::AlreadyUpToDate, |reason| {
        InstallAction::Reinstalled(ReinstallReason::Stale(reason))
    })
}

/// The first way the installed pack at `dest` differs from `source_dir`, or `None` if it
/// matches.
fn stale_reason(
    dest: &Utf8Path,
    source_dir: &Utf8Path,
    manifest: &PackManifest,
    receipt: &InstallMetadata,
) -> Option<StaleReason> {
    if !receipt_is_compatible(dest, receipt) {
        return Some(StaleReason::IncompatibleReceipt);
    }
    let source_version = manifest.metadata().version();
    if receipt.pack_version() != source_version {
        return Some(StaleReason::PackVersion {
            installed: receipt.pack_version().to_owned(),
            source: source_version.to_owned(),
        });
    }
    // Any manifest edit (a new `format`, extensions, aliases) reinstalls, even without a
    // version bump, so the installed copy never lags the one it was installed from.
    let installed_manifest = std::fs::read(dest.join(PACK_MANIFEST_FILE));
    let source_manifest = std::fs::read(source_dir.join(PACK_MANIFEST_FILE));
    if !matches!((installed_manifest, source_manifest), (Ok(a), Ok(b)) if a == b) {
        return Some(StaleReason::ManifestChanged);
    }
    if receipt.languages().len() != manifest.languages().len() {
        return Some(StaleReason::LanguagesChanged);
    }
    manifest
        .languages()
        .iter()
        .find_map(|(slug, entry)| language_stale_reason(slug, entry, source_dir, receipt))
}

fn language_stale_reason(
    slug: &LanguageSlug,
    entry: &crate::pack::PackLanguageEntry,
    source_dir: &Utf8Path,
    receipt: &InstallMetadata,
) -> Option<StaleReason> {
    let Some(rec) = receipt.languages().get(slug) else {
        return Some(StaleReason::LanguageAdded(slug.clone()));
    };
    let query_sha = std::fs::read(source_dir.join(entry.query())).map(|bytes| sha256_hex(&bytes));
    if query_sha.ok().as_deref() != Some(rec.query_sha256()) {
        return Some(StaleReason::QueryChanged(slug.clone()));
    }
    match entry.grammar() {
        PackGrammarSource::Build(spec) => (rec.grammar_repo()
            != canonicalize_repo_url(spec.repo())
            || rec.grammar_rev() != spec.rev())
        .then(|| StaleReason::GrammarChanged(slug.clone())),
        PackGrammarSource::Prebuilt(_) => Some(StaleReason::PrebuiltGrammar(slug.clone())),
    }
}

fn canonicalize_dir(dir: &Utf8Path) -> Result<Utf8PathBuf, Error> {
    let canonical = std::fs::canonicalize(dir).map_err(|err| Error::Fs {
        path: dir.to_owned(),
        source: err,
    })?;
    Utf8PathBuf::from_path_buf(canonical).map_err(|path| Error::NonUtf8Path { path })
}

/// A pack's source directory, ready to install, and the official registry ref it was fetched at.
struct FetchedPack {
    dir: Utf8PathBuf,
    catalog_ref: Option<&'static str>,
}

impl FetchedPack {
    /// A pack from a local directory, a git URL, or a registry override: no official ref.
    const fn unpinned(dir: Utf8PathBuf) -> Self {
        Self {
            dir,
            catalog_ref: None,
        }
    }
}

fn fetch_catalog_pack(name: &str, scratch: &Utf8Path) -> Result<FetchedPack, Error> {
    if let Ok(override_reg) = std::env::var(PACK_REGISTRY_ENV)
        && !override_reg.is_empty()
    {
        let local_candidate = Utf8Path::new(&override_reg).join(name);
        if local_candidate.join(PACK_MANIFEST_FILE).is_file() {
            return Ok(FetchedPack::unpinned(local_candidate));
        }
        // A registry override follows its default branch; only official packs are pinned.
        let dir = sparse_fetch_pack(&override_reg, "langs", name, "", scratch)?;
        if !dir.join(PACK_MANIFEST_FILE).is_file() {
            return Err(Error::UnknownPack {
                name: name.to_owned(),
            });
        }
        return Ok(FetchedPack::unpinned(dir));
    }

    let dir = sparse_fetch_pack(
        OFFICIAL_REGISTRY_REPO,
        OFFICIAL_REGISTRY_SUBDIR,
        name,
        OFFICIAL_PACK_REF,
        scratch,
    )
    .map_err(|err| {
        if let Error::GitCommand { detail, .. } = err {
            Error::PackRefUnavailable {
                name: name.to_owned(),
                pack_ref: OFFICIAL_PACK_REF,
                detail,
            }
        } else {
            err
        }
    })?;
    if !dir.join(PACK_MANIFEST_FILE).is_file() {
        return Err(Error::UnknownPack {
            name: name.to_owned(),
        });
    }
    Ok(FetchedPack {
        dir,
        catalog_ref: Some(OFFICIAL_PACK_REF),
    })
}

fn install_from_source_dir(
    packs_root: &Utf8Path,
    fetched: &FetchedPack,
    source: PackSource,
    reinstall: ReinstallMode,
) -> Result<InstalledPack, Error> {
    let source_dir = fetched.dir.as_path();
    let manifest_path = source_dir.join(PACK_MANIFEST_FILE);
    let manifest = PackManifest::load(&manifest_path)?;
    let pack_name = manifest.metadata().name().clone();

    std::fs::create_dir_all(packs_root).map_err(|err| Error::Fs {
        path: packs_root.to_owned(),
        source: err,
    })?;
    ensure_gitignore(packs_root);

    let lock_path = packs_root.join(".locks").join(format!("{pack_name}.lock"));
    let _pack_lock = LockedFile::acquire(&lock_path, LockMode::Exclusive, pack_name.as_str())?;

    let dest = packs_root.join(pack_name.as_str());
    let action = planned_action(&dest, source_dir, &manifest, reinstall);
    if action == InstallAction::AlreadyUpToDate {
        return Ok(InstalledPack {
            name: pack_name,
            version: manifest.metadata().version().to_owned(),
            languages: manifest.languages().keys().cloned().collect(),
            dest,
            action,
        });
    }

    // Stage inside `packs_root` so the final rename is same-filesystem and atomic.
    let stage_tmp = tempfile::Builder::new()
        .prefix(".installing-")
        .tempdir_in(packs_root.as_std_path())
        .map_err(|err| Error::Fs {
            path: packs_root.to_owned(),
            source: err,
        })?;
    let stage_dir = utf8_temp_path(&stage_tmp)?;

    copy_file(&manifest_path, &stage_dir.join(PACK_MANIFEST_FILE))?;

    let mut fetched_repos: HashMap<(String, String), Utf8PathBuf> = HashMap::new();
    let mut records: BTreeMap<LanguageSlug, InstalledLanguageRecord> = BTreeMap::new();
    let mut language_slugs = Vec::with_capacity(manifest.languages().len());
    let mut pack_abi = tree_sitter::LANGUAGE_VERSION;

    for (slug, entry) in manifest.languages() {
        let record = stage_language_entry(slug, entry, source_dir, &stage_dir, &mut fetched_repos)?;
        pack_abi = record.abi_version();
        records.insert(slug.clone(), record);
        language_slugs.push(slug.clone());
    }

    // Write receipt LAST inside staging dir via atomic write.
    let meta = InstallMetadata::new(
        source,
        fetched.catalog_ref.map(str::to_owned),
        manifest.metadata().version().to_owned(),
        host_target(),
        pack_abi,
        records,
    );
    let meta_path = stage_dir.join(INSTALL_META_FILE);
    let meta_toml = meta.to_toml(&meta_path, pack_name.as_str())?;
    write_atomic(&meta_path, meta_toml.as_bytes())?;

    if dest.exists() {
        rm_pack_dir(&dest, INSTALL_META_FILE)?;
    }

    let persisted = stage_tmp.keep();
    let persisted_utf8 =
        Utf8PathBuf::from_path_buf(persisted).map_err(|path| Error::NonUtf8Path { path })?;
    rename_with_retry(&persisted_utf8, &dest)?;

    Ok(InstalledPack {
        name: pack_name,
        version: manifest.metadata().version().to_owned(),
        languages: language_slugs,
        dest,
        action,
    })
}

fn stage_language_entry(
    slug: &LanguageSlug,
    entry: &crate::pack::PackLanguageEntry,
    source_dir: &Utf8Path,
    stage_dir: &Utf8Path,
    fetched_repos: &mut HashMap<(String, String), Utf8PathBuf>,
) -> Result<InstalledLanguageRecord, Error> {
    let display_name = entry.display_name(slug);
    let symbol = entry.symbol(slug);

    let src_query = source_dir.join(entry.query());
    let query_bytes = std::fs::read(&src_query).map_err(|err| Error::ReadFile {
        path: src_query.clone(),
        source: err,
    })?;
    let query_hash = sha256_hex(&query_bytes);
    let dst_query = stage_dir.join(entry.query());
    copy_file(&src_query, &dst_query)?;

    // Place each compiled library under an immutable content-keyed subdirectory so active
    // concurrent `dlopen` readers never observe an in-place overwrite.
    let (grammar_repo, grammar_rev, key_seed) = match entry.grammar() {
        PackGrammarSource::Prebuilt(raw_path) => (
            String::from("prebuilt"),
            raw_path.clone(),
            format!("prebuilt:{raw_path}:{query_hash}"),
        ),
        PackGrammarSource::Build(spec) => {
            let canon = canonicalize_repo_url(spec.repo());
            (
                canon.clone(),
                spec.rev().to_owned(),
                format!("{canon}:{}:{}:{query_hash}", spec.rev(), spec.path()),
            )
        }
    };
    let lib_bucket = short_sha256(key_seed.as_bytes());
    let lib_file = shared_lib_filename(slug);
    let rel_lib = format!("lib/{lib_bucket}/{lib_file}");
    let dst_lib = stage_dir.join(&rel_lib);
    if let Some(parent) = dst_lib.parent() {
        std::fs::create_dir_all(parent).map_err(|err| Error::Fs {
            path: parent.to_owned(),
            source: err,
        })?;
    }

    match entry.grammar() {
        PackGrammarSource::Prebuilt(raw_path) => {
            let src_lib = resolve_source_path(source_dir, raw_path);
            copy_file(&src_lib, &dst_lib)?;
        }
        PackGrammarSource::Build(spec) => {
            let repo_dir = ensure_grammar_checkout(spec, fetched_repos)?;
            let grammar_src = repo_dir.join(spec.path());
            compile_grammar(&display_name, &grammar_src, &dst_lib, &lib_file)?;
        }
    }

    let abi = validate_installed_language(&display_name, &dst_lib, &symbol, &dst_query)?;
    Ok(InstalledLanguageRecord::new(
        rel_lib,
        grammar_repo,
        grammar_rev,
        query_hash,
        abi,
    ))
}

fn validate_installed_language(
    display_name: &str,
    lib_path: &Utf8Path,
    symbol: &str,
    query_path: &Utf8Path,
) -> Result<usize, Error> {
    let query_source = std::fs::read_to_string(query_path).map_err(|err| Error::ReadFile {
        path: query_path.to_owned(),
        source: err,
    })?;
    let grammar = load_grammar(display_name, lib_path, symbol)?;
    let abi = grammar.language().abi_version();
    let query =
        Query::new(grammar.language(), &query_source).map_err(|err| Error::InvalidQuery {
            language: display_name.to_owned(),
            source: err,
        })?;
    CaptureKind::table_for_query(&query, display_name)?;
    Ok(abi)
}

fn ensure_grammar_checkout(
    spec: &GrammarBuildSpec,
    cache: &mut HashMap<(String, String), Utf8PathBuf>,
) -> Result<Utf8PathBuf, Error> {
    let key = (spec.repo().to_owned(), spec.rev().to_owned());
    if let Some(existing) = cache.get(&key) {
        return Ok(existing.clone());
    }

    let repo_path = Utf8Path::new(spec.repo());
    if repo_path.is_dir() && (spec.rev().is_empty() || spec.rev() == "HEAD") {
        let local = repo_path.to_owned();
        cache.insert(key, local.clone());
        return Ok(local);
    }

    let cache_root = cache_dir()?;
    let (checkout_dir, _oid) = fetch_and_checkout_cached(&cache_root, spec.repo(), spec.rev())?;
    cache.insert(key, checkout_dir.clone());
    Ok(checkout_dir)
}

fn compile_grammar(
    language_name: &str,
    src_dir: &Utf8Path,
    output_lib: &Utf8Path,
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            unused_variables,
            reason = "only the macOS install_name embeds the file name"
        )
    )]
    lib_file: &str,
) -> Result<(), Error> {
    let parser_c = src_dir.join("parser.c");
    if !parser_c.is_file() {
        return Err(Error::CompileGrammar {
            language: language_name.to_owned(),
            detail: format!("missing {parser_c}"),
        });
    }

    let scanner_c = src_dir.join("scanner.c");
    let compiler = find_c_compiler()?;

    let mut cmd = compiler_command(&compiler);
    cmd.arg("-O2");

    #[cfg(target_os = "macos")]
    {
        // Set @rpath install_name so macOS does not embed our `.installing-*` staging path in LC_ID_DYLIB.
        cmd.args([
            "-fPIC",
            "-dynamiclib",
            "-install_name",
            &format!("@rpath/{lib_file}"),
        ]);
    }
    #[cfg(target_os = "windows")]
    {
        cmd.arg("-shared");
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        cmd.args(["-fPIC", "-shared"]);
    }

    cmd.arg("-I").arg(src_dir.as_std_path());
    cmd.arg(parser_c.as_std_path());
    if scanner_c.is_file() {
        cmd.arg(scanner_c.as_std_path());
    }
    cmd.arg("-o").arg(output_lib.as_std_path());

    let output = cmd.output().map_err(|source| Error::LaunchCompiler {
        language: language_name.to_owned(),
        compiler,
        source,
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(Error::CompileGrammar {
            language: language_name.to_owned(),
            detail: stderr,
        });
    }

    Ok(())
}

/// The first of CC, cc, clang, gcc and zig cc that builds for bp's own architecture: bp can only load a
/// grammar library built for it. Windows arm64 runners, for one, put an `x86_64` `MinGW` gcc first
/// on PATH as `cc`.
fn find_c_compiler() -> Result<String, Error> {
    let mut candidates = Vec::new();
    if let Ok(cc) = std::env::var("CC")
        && !cc.is_empty()
    {
        candidates.push(cc);
    }
    candidates.push(String::from("cc"));
    candidates.push(String::from("clang"));
    candidates.push(String::from("gcc"));
    candidates.push(String::from("zig cc"));

    let mut other_targets = Vec::new();
    for candidate in candidates {
        let Ok(output) = compiler_command(&candidate).arg("-dumpmachine").output() else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        let target = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if targets_arch(&target, std::env::consts::ARCH) {
            return Ok(candidate);
        }
        other_targets.push(format!("{candidate} ({target})"));
    }

    if other_targets.is_empty() {
        Err(Error::CompilerNotFound)
    } else {
        Err(Error::CompilerWrongTarget {
            arch: std::env::consts::ARCH,
            found: other_targets.join(", "),
        })
    }
}

/// The command for a C compiler: CC's value, or a candidate such as `zig cc`. A value that names
/// an existing file is the program, so a path with spaces works; otherwise the first word is the
/// program and the rest are its arguments.
fn compiler_command(compiler: &str) -> Command {
    if Utf8Path::new(compiler).is_file() {
        return Command::new(compiler);
    }
    let mut words = compiler.split_whitespace();
    let mut cmd = Command::new(words.next().unwrap_or(compiler));
    cmd.args(words);
    cmd
}

/// Whether a compiler's target triple (from `-dumpmachine`) builds for `arch`, a value of
/// `std::env::consts::ARCH`. Apple's compilers name aarch64 `arm64`.
fn targets_arch(target: &str, arch: &str) -> bool {
    let target_arch = target.split('-').next().unwrap_or_default();
    target_arch == arch || (arch == "aarch64" && target_arch == "arm64")
}

fn copy_file(src: &Utf8Path, dst: &Utf8Path) -> Result<(), Error> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|err| Error::Fs {
            path: parent.to_owned(),
            source: err,
        })?;
    }
    std::fs::copy(src, dst).map_err(|err| Error::Fs {
        path: dst.to_owned(),
        source: err,
    })?;
    Ok(())
}

fn resolve_source_path(base_dir: &Utf8Path, raw: &str) -> Utf8PathBuf {
    let path = Utf8Path::new(raw);
    if path.is_absolute() {
        path.to_owned()
    } else {
        base_dir.join(path)
    }
}

fn utf8_temp_path(tmp: &TempDir) -> Result<Utf8PathBuf, Error> {
    Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).map_err(|path| Error::NonUtf8Path { path })
}

fn capitalize(slug: &str) -> String {
    let mut chars = slug.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests;
