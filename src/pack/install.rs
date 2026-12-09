use std::collections::BTreeMap;
use std::collections::HashMap;
use std::process::Command;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use rayon::prelude::*;
use tempfile::TempDir;
use tree_sitter::Query;

use crate::error::Error;
use crate::fs::LockMode;
use crate::fs::LockedFile;
use crate::fs::ensure_cachedir_tag;
use crate::fs::ensure_gitignore;
use crate::fs::rename_with_retry;
use crate::fs::rm_pack_dir;
use crate::fs::rm_rf;
use crate::fs::write_atomic;
use crate::lang::dynamic::load_grammar;
use crate::pack::CURRENT_RECEIPT_SCHEMA;
use crate::pack::Catalog;
use crate::pack::GrammarBuildSpec;
use crate::pack::INSTALL_META_FILE;
use crate::pack::InstallMetadata;
use crate::pack::InstalledLanguageRecord;
use crate::pack::LangDownloads;
use crate::pack::PACK_MANIFEST_FILE;
use crate::pack::PACK_REGISTRY_ENV;
use crate::pack::PackGrammarSource;
use crate::pack::PackManifest;
use crate::pack::cache_dir;
use crate::pack::git::Connectivity;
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
use crate::pack::validate_pack_name;

/// Whether to skip reinstalling packs whose receipt matches the target manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReinstallMode {
    IfNeeded,
    Force,
}

/// Options controlling pack installation, updates, and network access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallOptions {
    connectivity: Connectivity,
    reinstall: ReinstallMode,
    downloads: LangDownloads,
}

impl InstallOptions {
    #[must_use]
    pub const fn new(
        connectivity: Connectivity,
        reinstall: ReinstallMode,
        downloads: LangDownloads,
    ) -> Self {
        Self {
            connectivity,
            reinstall,
            downloads,
        }
    }

    #[must_use]
    pub const fn connectivity(self) -> Connectivity {
        self.connectivity
    }

    #[must_use]
    pub const fn reinstall(self) -> ReinstallMode {
        self.reinstall
    }

    #[must_use]
    pub const fn downloads(self) -> LangDownloads {
        self.downloads
    }
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            connectivity: Connectivity::Online,
            reinstall: ReinstallMode::IfNeeded,
            downloads: LangDownloads::Manual,
        }
    }
}

/// Whether a pack was freshly installed/rebuilt or skipped as already up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    Installed,
    AlreadyUpToDate,
}

/// Summary returned after installing or updating a language pack.
#[derive(Debug, Clone)]
pub struct InstalledPack {
    name: String,
    version: String,
    languages: Vec<String>,
    dest: Utf8PathBuf,
    action: InstallAction,
}

impl InstalledPack {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    #[must_use]
    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    #[must_use]
    pub fn dest(&self) -> &Utf8Path {
        &self.dest
    }

    #[must_use]
    pub const fn action(&self) -> InstallAction {
        self.action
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

enum PackTarget {
    Catalog(String),
    LocalPath(Utf8PathBuf),
    GitUrl(String),
}

/// Install a single language pack using default online, idempotent options.
pub fn install_pack(packs_root: &Utf8Path, target: &str) -> Result<InstalledPack, Error> {
    install_pack_with_options(packs_root, target, InstallOptions::default())
}

/// Install a single language pack with explicit connectivity, reinstall, and download policy.
pub fn install_pack_with_options(
    packs_root: &Utf8Path,
    target: &str,
    options: InstallOptions,
) -> Result<InstalledPack, Error> {
    let resolved = resolve_target(target)?;

    // Fast path for catalog packs under `IfNeeded` or `Never`: check existing healthy receipt
    // before touching the network so repeated `bp lang add rust` is an instant no-op.
    if let PackTarget::Catalog(ref catalog_name) = resolved
        && let Some(existing) = try_short_circuit_catalog(packs_root, catalog_name, options)
    {
        return Ok(existing);
    }

    if options.downloads().is_never() && !matches!(resolved, PackTarget::LocalPath(_)) {
        return Err(Error::DownloadsDisabled {
            pack: target.to_owned(),
        });
    }

    let fetch_tmp = tempfile::tempdir().map_err(|err| Error::Fs {
        path: packs_root.to_owned(),
        source: err,
    })?;
    let fetch_root = utf8_temp_path(&fetch_tmp)?;

    let (source_dir, source_id) = match resolved {
        PackTarget::LocalPath(dir) => (dir.clone(), format!("path:{dir}")),
        PackTarget::GitUrl(url) => {
            let clone_dir = fetch_root.join("pack-repo");
            let _ = run_git_capture(
                None,
                &["clone", "--depth", "1", url.as_str(), clone_dir.as_str()],
                options.connectivity(),
                Some(url.as_str()),
            )?;
            (clone_dir, format!("git:{url}"))
        }
        PackTarget::Catalog(name) => {
            let dir = fetch_catalog_pack(&name, &fetch_root, options.connectivity())?;
            (dir, format!("catalog:{name}"))
        }
    };

    install_from_source_dir(packs_root, &source_dir, &source_id, options)
}

/// Install multiple language packs concurrently, collecting and sorting any per-target failures.
pub fn install_packs_parallel(
    packs_root: &Utf8Path,
    targets: &[String],
    options: InstallOptions,
) -> Result<Vec<InstalledPack>, Error> {
    let mut unique: Vec<String> = Vec::with_capacity(targets.len());
    for target in targets {
        if !unique.contains(target) {
            unique.push(target.clone());
        }
    }

    let outcomes: Vec<(String, Result<InstalledPack, Error>)> = unique
        .par_iter()
        .map(|target| {
            (
                target.clone(),
                install_pack_with_options(packs_root, target, options),
            )
        })
        .collect();

    collect_batch_outcomes(outcomes)
}

/// Remove an installed (or broken/dangling) language pack by name.
pub fn remove_pack(packs_root: &Utf8Path, name: &str) -> Result<Utf8PathBuf, Error> {
    let normalized = name.to_ascii_lowercase();
    validate_pack_name(&normalized)?;

    let lock_path = packs_root.join(".locks").join(format!("{normalized}.lock"));
    let _pack_lock = LockedFile::acquire(&lock_path, LockMode::Exclusive, &normalized)?;

    let target = packs_root.join(&normalized);
    if !target.exists() {
        return Err(Error::PackNotInstalled { name: normalized });
    }
    rm_pack_dir(&target, INSTALL_META_FILE)?;
    Ok(target)
}

/// Update one or more installed packs in parallel (or all installed packs when `names` is empty).
pub fn update_packs(
    packs_root: &Utf8Path,
    names: &[String],
    options: InstallOptions,
) -> Result<Vec<InstalledPack>, Error> {
    let installed = list_installed_packs(packs_root)?;
    let targets: Vec<(String, String)> = if names.is_empty() {
        installed
            .into_iter()
            .map(|pack| (pack.name().to_owned(), pack.source().to_owned()))
            .collect()
    } else {
        let mut out = Vec::with_capacity(names.len());
        for raw_name in names {
            let normalized = raw_name.to_ascii_lowercase();
            let found = installed
                .iter()
                .find(|pack| pack.name() == normalized)
                .ok_or_else(|| Error::PackNotInstalled {
                    name: normalized.clone(),
                })?;
            out.push((found.name().to_owned(), found.source().to_owned()));
        }
        out
    };

    let outcomes: Vec<(String, Result<InstalledPack, Error>)> = targets
        .par_iter()
        .map(|(name, source)| {
            let install_target = source
                .strip_prefix("catalog:")
                .or_else(|| source.strip_prefix("path:"))
                .or_else(|| source.strip_prefix("git:"))
                .unwrap_or(name.as_str());
            (
                name.clone(),
                install_pack_with_options(packs_root, install_target, options),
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
pub fn init_pack(target_dir: &Utf8Path, name: &str) -> Result<Utf8PathBuf, Error> {
    let normalized = name.to_ascii_lowercase();
    validate_pack_name(&normalized)?;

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
description = "{normalized} complexity metrics"

[languages.{normalized}]
name = "{display}"
extensions = ["{normalized}"]
aliases = []
test_files = ["tests/**", "**/tests/**"]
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
        display = capitalize(&normalized),
    );

    let query_body = format!(
        r"; Tree-sitter metrics query for {normalized}.
; Map your grammar's CST nodes to backpressure's capture vocabulary:
;   @function, @function.name, @lambda
;   @branch.if, @branch.elif, @branch.else
;   @branch.switch, @branch.arm, @branch.arm.default
;   @branch.ternary, @branch.catch
;   @loop, @logical.and, @logical.or
;   @exit, @jump.labeled, @test, @test.scope, @comment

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
    let mut errors: Vec<(String, String)> = Vec::new();
    for (target, res) in outcomes {
        match res {
            Ok(pack) => installed.push(pack),
            Err(err) => errors.push((target, err.to_string())),
        }
    }
    if errors.is_empty() {
        return Ok(installed);
    }
    errors.sort_by(|a, b| a.0.cmp(&b.0));
    let details = errors
        .into_iter()
        .map(|(target, msg)| format!("  - {target}: {msg}"))
        .collect::<Vec<_>>()
        .join("\n");
    Err(Error::BatchPack { details })
}

fn try_short_circuit_catalog(
    packs_root: &Utf8Path,
    catalog_name: &str,
    options: InstallOptions,
) -> Option<InstalledPack> {
    if options.reinstall() == ReinstallMode::Force {
        return None;
    }
    let dest = packs_root.join(catalog_name);
    let receipt_path = dest.join(INSTALL_META_FILE);
    let manifest_path = dest.join(PACK_MANIFEST_FILE);
    if !receipt_path.is_file() || !manifest_path.is_file() {
        return None;
    }
    let receipt = InstallMetadata::load(&receipt_path).ok()?;
    let manifest = PackManifest::load(&manifest_path).ok()?;
    let allow_cached =
        options.downloads().is_never() || options.connectivity() == Connectivity::Offline;
    if allow_cached && receipt_is_compatible(&dest, &receipt) {
        return Some(InstalledPack {
            name: catalog_name.to_owned(),
            version: manifest.metadata().version().to_owned(),
            languages: manifest.languages().keys().cloned().collect(),
            dest,
            action: InstallAction::AlreadyUpToDate,
        });
    }
    None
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

fn installed_matches_manifest(
    dest: &Utf8Path,
    source_dir: &Utf8Path,
    manifest: &PackManifest,
    receipt: &InstallMetadata,
) -> bool {
    if !receipt_is_compatible(dest, receipt) {
        return false;
    }
    if receipt.pack_version() != manifest.metadata().version() {
        return false;
    }
    if receipt.languages().len() != manifest.languages().len() {
        return false;
    }

    for (slug, entry) in manifest.languages() {
        let normalized_slug = slug.to_ascii_lowercase();
        let Some(rec) = receipt.languages().get(&normalized_slug) else {
            return false;
        };
        let Ok(query_bytes) = std::fs::read(source_dir.join(entry.query())) else {
            return false;
        };
        if rec.query_sha256() != sha256_hex(&query_bytes) {
            return false;
        }
        match entry.grammar() {
            PackGrammarSource::Build(spec) => {
                if rec.grammar_repo() != canonicalize_repo_url(spec.repo())
                    || rec.grammar_rev() != spec.rev()
                {
                    return false;
                }
            }
            PackGrammarSource::Prebuilt(_) => {
                // Local prebuilt binaries may be recompiled in place without changing version.
                return false;
            }
        }
    }

    true
}

fn resolve_target(target: &str) -> Result<PackTarget, Error> {
    if is_git_url(target) {
        return Ok(PackTarget::GitUrl(target.to_owned()));
    }

    let candidate = Utf8Path::new(target);
    if candidate.exists() {
        let canonical = std::fs::canonicalize(candidate).map_err(|err| Error::Fs {
            path: candidate.to_owned(),
            source: err,
        })?;
        let utf8 =
            Utf8PathBuf::from_path_buf(canonical).map_err(|path| Error::NonUtf8Path { path })?;
        return Ok(PackTarget::LocalPath(utf8));
    }

    if let Some(pack) = Catalog::embedded().find(target) {
        return Ok(PackTarget::Catalog(pack.name().to_owned()));
    }

    Err(Error::UnknownPack {
        name: target.to_owned(),
    })
}

fn is_git_url(target: &str) -> bool {
    target.starts_with("https://")
        || target.starts_with("http://")
        || target.starts_with("ssh://")
        || target.starts_with("git@")
        || target.starts_with("file://")
}

fn fetch_catalog_pack(
    name: &str,
    scratch: &Utf8Path,
    connectivity: Connectivity,
) -> Result<Utf8PathBuf, Error> {
    if let Ok(override_reg) = std::env::var(PACK_REGISTRY_ENV)
        && !override_reg.is_empty()
    {
        let local_candidate = Utf8Path::new(&override_reg).join(name);
        if local_candidate.join(PACK_MANIFEST_FILE).is_file() {
            return Ok(local_candidate);
        }
        let dir = sparse_fetch_pack(&override_reg, "langs", name, scratch, connectivity)?;
        if !dir.join(PACK_MANIFEST_FILE).is_file() {
            return Err(Error::UnknownPack {
                name: name.to_owned(),
            });
        }
        return Ok(dir);
    }

    let catalog = Catalog::embedded();
    let dir = sparse_fetch_pack(
        catalog.registry_repo(),
        catalog.registry_subdir(),
        name,
        scratch,
        connectivity,
    )?;
    if !dir.join(PACK_MANIFEST_FILE).is_file() {
        return Err(Error::UnknownPack {
            name: name.to_owned(),
        });
    }
    Ok(dir)
}

fn install_from_source_dir(
    packs_root: &Utf8Path,
    source_dir: &Utf8Path,
    source_id: &str,
    options: InstallOptions,
) -> Result<InstalledPack, Error> {
    let manifest_path = source_dir.join(PACK_MANIFEST_FILE);
    let manifest = PackManifest::load(&manifest_path)?;
    let pack_name = manifest.metadata().name().to_ascii_lowercase();
    validate_pack_name(&pack_name)?;

    std::fs::create_dir_all(packs_root).map_err(|err| Error::Fs {
        path: packs_root.to_owned(),
        source: err,
    })?;
    ensure_gitignore(packs_root);

    let lock_path = packs_root.join(".locks").join(format!("{pack_name}.lock"));
    let _pack_lock = LockedFile::acquire(&lock_path, LockMode::Exclusive, &pack_name)?;

    let dest = packs_root.join(&pack_name);
    if options.reinstall() == ReinstallMode::IfNeeded {
        let receipt_path = dest.join(INSTALL_META_FILE);
        if receipt_path.is_file()
            && let Ok(existing_receipt) = InstallMetadata::load(&receipt_path)
            && installed_matches_manifest(&dest, source_dir, &manifest, &existing_receipt)
        {
            return Ok(InstalledPack {
                name: pack_name,
                version: manifest.metadata().version().to_owned(),
                languages: manifest.languages().keys().cloned().collect(),
                dest,
                action: InstallAction::AlreadyUpToDate,
            });
        }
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
    let mut records: BTreeMap<String, InstalledLanguageRecord> = BTreeMap::new();
    let mut language_slugs = Vec::with_capacity(manifest.languages().len());
    let mut pack_abi = tree_sitter::LANGUAGE_VERSION;

    for (slug, entry) in manifest.languages() {
        let normalized_slug = slug.to_ascii_lowercase();
        let record = stage_language_entry(
            &normalized_slug,
            entry,
            source_dir,
            &stage_dir,
            options.connectivity(),
            &mut fetched_repos,
        )?;
        pack_abi = record.abi_version();
        records.insert(normalized_slug.clone(), record);
        language_slugs.push(normalized_slug);
    }

    // Write receipt LAST inside staging dir via atomic write.
    let meta = InstallMetadata::new(
        source_id.to_owned(),
        manifest.metadata().version().to_owned(),
        host_target(),
        pack_abi,
        records,
    );
    let meta_path = stage_dir.join(INSTALL_META_FILE);
    let meta_toml = meta.to_toml(&meta_path, &pack_name)?;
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
        action: InstallAction::Installed,
    })
}

fn stage_language_entry(
    normalized_slug: &str,
    entry: &crate::pack::PackLanguageEntry,
    source_dir: &Utf8Path,
    stage_dir: &Utf8Path,
    connectivity: Connectivity,
    fetched_repos: &mut HashMap<(String, String), Utf8PathBuf>,
) -> Result<InstalledLanguageRecord, Error> {
    let display_name = entry.display_name(normalized_slug);
    let symbol = entry.symbol(normalized_slug);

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
    let lib_file = shared_lib_filename(normalized_slug);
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
            let repo_dir = ensure_grammar_checkout(spec, connectivity, fetched_repos)?;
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
    let (ts_language, _library) = load_grammar(display_name, lib_path, symbol)?;
    let abi = ts_language.abi_version();
    let _query = Query::new(&ts_language, &query_source).map_err(|err| Error::InvalidQuery {
        language: display_name.to_owned(),
        source: err,
    })?;
    Ok(abi)
}

fn ensure_grammar_checkout(
    spec: &GrammarBuildSpec,
    connectivity: Connectivity,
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
    let (checkout_dir, _oid) =
        fetch_and_checkout_cached(&cache_root, spec.repo(), spec.rev(), connectivity)?;
    cache.insert(key, checkout_dir.clone());
    Ok(checkout_dir)
}

fn compile_grammar(
    language_name: &str,
    src_dir: &Utf8Path,
    output_lib: &Utf8Path,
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

    let mut cmd = Command::new(&compiler);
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
        let _unused = lib_file;
        cmd.arg("-shared");
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let _unused = lib_file;
        cmd.args(["-fPIC", "-shared"]);
    }

    cmd.arg("-I").arg(src_dir.as_std_path());
    cmd.arg(parser_c.as_std_path());
    if scanner_c.is_file() {
        cmd.arg(scanner_c.as_std_path());
    }
    cmd.arg("-o").arg(output_lib.as_std_path());

    let output = cmd.output().map_err(|err| Error::CompileGrammar {
        language: language_name.to_owned(),
        detail: format!("failed to launch `{compiler}`: {err}"),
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

    for candidate in candidates {
        if Command::new(&candidate)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
        {
            return Ok(candidate);
        }
    }

    Err(Error::CompilerNotFound)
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
