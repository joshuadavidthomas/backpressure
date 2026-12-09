use std::collections::BTreeMap;
use std::collections::HashMap;
use std::process::Command;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use tempfile::TempDir;
use tree_sitter::Query;

use crate::error::Error;
use crate::lang::dynamic::load_grammar;
use crate::pack::Catalog;
use crate::pack::GrammarBuildSpec;
use crate::pack::INSTALL_META_FILE;
use crate::pack::InstallMetadata;
use crate::pack::PACK_MANIFEST_FILE;
use crate::pack::PACK_REGISTRY_ENV;
use crate::pack::PackGrammarSource;
use crate::pack::PackManifest;
use crate::pack::list_installed_packs;
use crate::pack::shared_lib_filename;
use crate::pack::validate_pack_name;

/// Summary returned after installing or updating a language pack.
#[derive(Debug, Clone)]
pub struct InstalledPack {
    name: String,
    version: String,
    languages: Vec<String>,
    dest: Utf8PathBuf,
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
}

enum PackTarget {
    Catalog(String),
    LocalPath(Utf8PathBuf),
    GitUrl(String),
}

/// Install a language pack from a catalog name, local directory, or git URL.
pub fn install_pack(packs_root: &Utf8Path, target: &str) -> Result<InstalledPack, Error> {
    let resolved = resolve_target(target)?;
    let fetch_tmp = tempfile::tempdir().map_err(|err| Error::Fs {
        path: packs_root.to_owned(),
        source: err,
    })?;
    let fetch_root = utf8_temp_path(&fetch_tmp)?;

    let (source_dir, source_id) = match resolved {
        PackTarget::LocalPath(dir) => (dir.clone(), format!("path:{dir}")),
        PackTarget::GitUrl(url) => {
            let clone_dir = fetch_root.join("pack-repo");
            run_git(
                None,
                &["clone", "--depth", "1", url.as_str(), clone_dir.as_str()],
            )?;
            (clone_dir, format!("git:{url}"))
        }
        PackTarget::Catalog(name) => {
            let dir = fetch_catalog_pack(&name, &fetch_root)?;
            (dir, format!("catalog:{name}"))
        }
    };

    install_from_source_dir(packs_root, &source_dir, &source_id)
}

/// Remove an installed language pack by name.
pub fn remove_pack(packs_root: &Utf8Path, name: &str) -> Result<Utf8PathBuf, Error> {
    let normalized = name.to_ascii_lowercase();
    validate_pack_name(&normalized)?;
    let target = packs_root.join(&normalized);
    if !target.is_dir() {
        return Err(Error::PackNotInstalled { name: normalized });
    }
    std::fs::remove_dir_all(&target).map_err(|err| Error::Fs {
        path: target.clone(),
        source: err,
    })?;
    Ok(target)
}

/// Update one or more installed packs (or all installed packs when `names` is empty).
pub fn update_packs(packs_root: &Utf8Path, names: &[String]) -> Result<Vec<InstalledPack>, Error> {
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

    let mut updated = Vec::with_capacity(targets.len());
    for (name, source) in targets {
        let install_target = source
            .strip_prefix("catalog:")
            .or_else(|| source.strip_prefix("path:"))
            .or_else(|| source.strip_prefix("git:"))
            .unwrap_or(&name);
        updated.push(install_pack(packs_root, install_target)?);
    }
    Ok(updated)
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

    std::fs::write(&manifest_path, manifest_body).map_err(|err| Error::Fs {
        path: manifest_path.clone(),
        source: err,
    })?;
    std::fs::write(&query_path, query_body).map_err(|err| Error::Fs {
        path: query_path,
        source: err,
    })?;

    Ok(manifest_path)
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

fn fetch_catalog_pack(name: &str, scratch: &Utf8Path) -> Result<Utf8PathBuf, Error> {
    if let Ok(override_reg) = std::env::var(PACK_REGISTRY_ENV)
        && !override_reg.is_empty()
    {
        let local_candidate = Utf8Path::new(&override_reg).join(name);
        if local_candidate.join(PACK_MANIFEST_FILE).is_file() {
            return Ok(local_candidate);
        }
        return sparse_fetch_pack(&override_reg, "langs", name, scratch);
    }

    let catalog = Catalog::embedded();
    sparse_fetch_pack(
        catalog.registry_repo(),
        catalog.registry_subdir(),
        name,
        scratch,
    )
}

fn sparse_fetch_pack(
    repo: &str,
    subdir: &str,
    name: &str,
    scratch: &Utf8Path,
) -> Result<Utf8PathBuf, Error> {
    let checkout_dir = scratch.join("registry");
    let rel_pack = if subdir.is_empty() {
        name.to_owned()
    } else {
        format!("{subdir}/{name}")
    };

    run_git(
        None,
        &[
            "clone",
            "--depth",
            "1",
            "--filter=blob:none",
            "--no-checkout",
            repo,
            checkout_dir.as_str(),
        ],
    )?;
    run_git(
        Some(&checkout_dir),
        &["sparse-checkout", "set", "--cone", rel_pack.as_str()],
    )?;
    run_git(Some(&checkout_dir), &["checkout"])?;

    let pack_dir = checkout_dir.join(&rel_pack);
    if !pack_dir.join(PACK_MANIFEST_FILE).is_file() {
        return Err(Error::UnknownPack {
            name: name.to_owned(),
        });
    }
    Ok(pack_dir)
}

fn install_from_source_dir(
    packs_root: &Utf8Path,
    source_dir: &Utf8Path,
    source_id: &str,
) -> Result<InstalledPack, Error> {
    let manifest_path = source_dir.join(PACK_MANIFEST_FILE);
    let manifest = PackManifest::load(&manifest_path)?;
    let pack_name = manifest.metadata().name().to_ascii_lowercase();
    validate_pack_name(&pack_name)?;

    std::fs::create_dir_all(packs_root).map_err(|err| Error::Fs {
        path: packs_root.to_owned(),
        source: err,
    })?;

    // Stage inside `packs_root` so the final rename is same-filesystem and atomic.
    let stage_tmp = tempfile::Builder::new()
        .prefix(".installing-")
        .tempdir_in(packs_root.as_std_path())
        .map_err(|err| Error::Fs {
            path: packs_root.to_owned(),
            source: err,
        })?;
    let stage_dir = utf8_temp_path(&stage_tmp)?;
    let lib_dir = stage_dir.join("lib");
    std::fs::create_dir_all(&lib_dir).map_err(|err| Error::Fs {
        path: lib_dir.clone(),
        source: err,
    })?;

    copy_file(&manifest_path, &stage_dir.join(PACK_MANIFEST_FILE))?;

    let build_tmp = tempfile::tempdir().map_err(|err| Error::Fs {
        path: packs_root.to_owned(),
        source: err,
    })?;
    let build_root = utf8_temp_path(&build_tmp)?;
    let mut fetched_repos: HashMap<(String, String), Utf8PathBuf> = HashMap::new();
    let mut libraries: BTreeMap<String, String> = BTreeMap::new();
    let mut language_slugs = Vec::with_capacity(manifest.languages().len());

    for (slug, entry) in manifest.languages() {
        let normalized_slug = slug.to_ascii_lowercase();
        let display_name = entry.display_name(&normalized_slug);
        let symbol = entry.symbol(&normalized_slug);

        // Copy query file into staged pack directory.
        let src_query = source_dir.join(entry.query());
        let dst_query = stage_dir.join(entry.query());
        copy_file(&src_query, &dst_query)?;

        // Prepare or compile the shared library.
        let lib_file = shared_lib_filename(&normalized_slug);
        let rel_lib = format!("lib/{lib_file}");
        let dst_lib = lib_dir.join(&lib_file);

        match entry.grammar() {
            PackGrammarSource::Prebuilt(raw_path) => {
                let src_lib = resolve_source_path(source_dir, raw_path);
                copy_file(&src_lib, &dst_lib)?;
            }
            PackGrammarSource::Build(spec) => {
                let repo_dir = ensure_grammar_checkout(spec, &build_root, &mut fetched_repos)?;
                let grammar_src = repo_dir.join(spec.path());
                compile_grammar(&display_name, &grammar_src, &dst_lib)?;
            }
        }

        // Validate library ABI and `.scm` query before finalizing installation.
        validate_installed_language(&display_name, &dst_lib, &symbol, &dst_query)?;

        libraries.insert(normalized_slug.clone(), rel_lib);
        language_slugs.push(normalized_slug);
    }

    let meta = InstallMetadata::new(source_id.to_owned(), libraries);
    let meta_toml = toml::to_string_pretty(&meta).map_err(|err| Error::InvalidPackManifest {
        pack: pack_name.clone(),
        path: stage_dir.join(INSTALL_META_FILE),
        detail: err.to_string(),
    })?;
    let meta_path = stage_dir.join(INSTALL_META_FILE);
    std::fs::write(&meta_path, meta_toml).map_err(|err| Error::Fs {
        path: meta_path,
        source: err,
    })?;

    let dest = packs_root.join(&pack_name);
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|err| Error::Fs {
            path: dest.clone(),
            source: err,
        })?;
    }

    let persisted = stage_tmp.keep();
    std::fs::rename(&persisted, &dest).map_err(|err| Error::Fs {
        path: dest.clone(),
        source: err,
    })?;

    Ok(InstalledPack {
        name: pack_name,
        version: manifest.metadata().version().to_owned(),
        languages: language_slugs,
        dest,
    })
}

fn validate_installed_language(
    display_name: &str,
    lib_path: &Utf8Path,
    symbol: &str,
    query_path: &Utf8Path,
) -> Result<(), Error> {
    let query_source = std::fs::read_to_string(query_path).map_err(|err| Error::ReadFile {
        path: query_path.to_owned(),
        source: err,
    })?;
    let (ts_language, _library) = load_grammar(display_name, lib_path, symbol)?;
    let _query = Query::new(&ts_language, &query_source).map_err(|err| Error::InvalidQuery {
        language: display_name.to_owned(),
        source: err,
    })?;
    Ok(())
}

fn ensure_grammar_checkout(
    spec: &GrammarBuildSpec,
    build_root: &Utf8Path,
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

    let checkout_dir = build_root.join(format!("grammar-{}", cache.len()));
    std::fs::create_dir_all(&checkout_dir).map_err(|err| Error::Fs {
        path: checkout_dir.clone(),
        source: err,
    })?;

    run_git(Some(&checkout_dir), &["init", "-q"])?;
    run_git(
        Some(&checkout_dir),
        &["remote", "add", "origin", spec.repo()],
    )?;
    run_git(
        Some(&checkout_dir),
        &["fetch", "--depth", "1", "origin", spec.rev()],
    )?;
    run_git(Some(&checkout_dir), &["checkout", "-q", "FETCH_HEAD"])?;

    cache.insert(key, checkout_dir.clone());
    Ok(checkout_dir)
}

fn compile_grammar(
    language_name: &str,
    src_dir: &Utf8Path,
    output_lib: &Utf8Path,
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
        cmd.args(["-fPIC", "-dynamiclib"]);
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

fn run_git(cwd: Option<&Utf8Path>, args: &[&str]) -> Result<(), Error> {
    let mut cmd = Command::new("git");
    if let Some(dir) = cwd {
        cmd.current_dir(dir.as_std_path());
    }
    cmd.args(args);
    let output = cmd.output().map_err(Error::GitIo)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(Error::GitCommand {
            command: format!("git {}", args.join(" ")),
            detail: stderr,
        });
    }
    Ok(())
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
