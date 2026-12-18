use std::collections::HashSet;

use backpressure::error::Error;
use backpressure::fs::LockMode;
use backpressure::fs::LockedFile;
use backpressure::fs::ensure_cachedir_tag;
use backpressure::fs::ensure_gitignore;
use backpressure::fs::rm_rf;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::metrics::MetricKind;
use backpressure::metrics::RepoReport;
use backpressure::pack::Catalog;
use backpressure::pack::INSTALL_META_FILE;
use backpressure::pack::InstallMetadata;
use backpressure::pack::PACK_MANIFEST_FILE;
use backpressure::pack::PackEntryStatus;
use backpressure::pack::PackManifest;
use backpressure::pack::PackName;
use backpressure::pack::PackSource;
use backpressure::pack::SUPPORTED_PACK_FORMAT;
use backpressure::pack::git::GIT_CACHE_BUCKET;
use backpressure::pack::git::canonicalize_repo_url;
use backpressure::pack::inspect_installed_packs;
use backpressure::pack::install::CacheMaintenance;
use backpressure::pack::install::InstallAction;
use backpressure::pack::install::ReinstallMode;
use backpressure::pack::install::ReinstallReason;
use backpressure::pack::install::StaleReason;
use backpressure::pack::install::init_pack;
use backpressure::pack::install::install_pack;
use backpressure::pack::install::install_packs_parallel;
use backpressure::pack::install::maintain_cache;
use backpressure::pack::install::remove_pack;
use backpressure::pack::install::update_packs;
use backpressure::pack::list_installed_packs;
use backpressure::pack::load_installed_packs;
use backpressure::render;
use backpressure::render::ColorPreference;
use backpressure::render::DuplicatesRenderOptions;
use backpressure::render::OutputFormat;
use backpressure::render::PackListScope;
use backpressure::render::RenderOptions;
use backpressure::render::ViewMode;
use backpressure::walk::WalkOptions;
use backpressure::walk::analyze_paths;
use camino::Utf8Path;
use camino::Utf8PathBuf;

#[path = "support/registry.rs"]
mod support;

#[test]
fn embedded_catalog_and_official_pack_manifests_are_valid() {
    let catalog = Catalog::embedded();
    assert!(!catalog.packs().is_empty());

    let packs_root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("langs");
    let mut pack_dirs: Vec<String> = std::fs::read_dir(&packs_root)
        .expect("read langs/")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join(PACK_MANIFEST_FILE).is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    pack_dirs.sort();
    let catalog_names: Vec<&str> = catalog
        .packs()
        .iter()
        .map(backpressure::pack::CatalogPack::name)
        .collect();
    assert_eq!(
        catalog_names, pack_dirs,
        "every pack under langs/ should parse into the embedded catalog"
    );

    for entry in catalog.packs() {
        let pack_dir = packs_root.join(entry.name());
        let manifest_path = pack_dir.join(PACK_MANIFEST_FILE);
        let manifest = PackManifest::load(&manifest_path)
            .expect("every catalog pack should have a valid pack.toml");
        assert_eq!(manifest.metadata().name().as_str(), entry.name());
        for ext in entry.extensions() {
            assert_eq!(
                catalog
                    .pack_for_extension(ext)
                    .map(backpressure::pack::CatalogPack::name),
                Some(entry.name()),
                "extension .{ext} should map uniquely to pack `{}`",
                entry.name()
            );
        }
        for alias in entry.aliases() {
            assert_eq!(
                catalog
                    .find(alias)
                    .map(backpressure::pack::CatalogPack::name),
                Some(entry.name()),
                "alias `{alias}` should resolve to pack `{}`",
                entry.name()
            );
        }
        for lang in manifest.languages().values() {
            assert!(
                pack_dir.join(lang.query()).is_file(),
                "missing query {} in {}",
                lang.query(),
                pack_dir
            );
        }
    }
}

#[test]
fn catalog_derives_display_and_extension_order_from_manifests() {
    let catalog = Catalog::embedded();
    for (name, display) in [
        ("rust", "Rust"),
        ("typescript", "TypeScript"),
        ("cpp", "C++"),
        ("csharp", "C#"),
        ("exact", "Exact"),
    ] {
        assert_eq!(
            catalog
                .find(name)
                .map(backpressure::pack::CatalogPack::display),
            Some(display),
            "pack `{name}` should display as `{display}`"
        );
    }
    assert_eq!(
        catalog
            .find("typescript")
            .map(backpressure::pack::CatalogPack::extensions),
        Some(["ts", "mts", "cts", "tsx"].map(String::from).as_slice()),
        "the primary language's extensions come first"
    );
}

#[test]
fn scan_and_suggest_reports_missing_packs_on_empty_registry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    std::fs::write(root.join("main.rs"), "fn main() {}\n").expect("write rs");
    std::fs::write(root.join("lib.rs"), "pub fn helper() {}\n").expect("write rs");
    std::fs::write(
        root.join("app.tsx"),
        "export function App() { return null; }\n",
    )
    .expect("write tsx");
    std::fs::write(root.join("README.md"), "# notes\n").expect("write md");

    let empty = LanguageRegistry::new();
    let options = WalkOptions::new(HashSet::new());
    let report = analyze_paths(&[root], &empty, &options).expect("walk should succeed");

    assert_eq!(report.files(), 0);
    assert_eq!(report.uninstalled_packs().len(), 2);
    assert_eq!(report.uninstalled_packs()[0].pack(), "rust");
    assert_eq!(report.uninstalled_packs()[0].files(), 2);
    assert_eq!(report.uninstalled_packs()[1].pack(), "typescript");
    assert_eq!(report.uninstalled_packs()[1].files(), 1);

    let mut out = Vec::new();
    let render_opts = RenderOptions::new(
        ViewMode::Overview,
        OutputFormat::Text,
        MetricKind::Cognitive,
        None,
    );
    render::report(&report, render_opts, &mut out).expect("render text");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("No language packs installed"));
    assert!(text.contains("bp lang add rust typescript"));

    let mut json_out = Vec::new();
    let json_opts = RenderOptions::new(
        ViewMode::Overview,
        OutputFormat::Json,
        MetricKind::Cognitive,
        None,
    );
    render::report(&report, json_opts, &mut json_out).expect("render json");
    let json: serde_json::Value = serde_json::from_slice(&json_out).expect("valid json");
    assert_eq!(json["uninstalled_packs"][0]["pack"], "rust");
    assert_eq!(json["uninstalled_packs"][0]["files"], 2);
    assert_eq!(json["uninstalled_packs"][1]["pack"], "typescript");
}

#[test]
fn partial_pack_coverage_renders_normal_metrics_plus_skipped_hint() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    std::fs::write(root.join("main.rs"), "fn main() {}\n").expect("write rs");
    std::fs::write(root.join("script.py"), "def run():\n    return 1\n").expect("write py");

    // Register only Rust, leaving Python uninstalled.
    let rust_only = support::pack_registry(&["rust"]).expect("rust pack");

    let options = WalkOptions::new(HashSet::new());
    let report = analyze_paths(&[root], &rust_only, &options).expect("walk");

    assert_eq!(report.files(), 1);
    assert_eq!(report.uninstalled_packs().len(), 1);
    assert_eq!(report.uninstalled_packs()[0].pack(), "python");

    let mut out = Vec::new();
    let render_opts = RenderOptions::new(
        ViewMode::Overview,
        OutputFormat::Text,
        MetricKind::Cognitive,
        None,
    );
    render::report(&report, render_opts, &mut out).expect("render");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("Overview"));
    assert!(text.contains("Skipped 1 Python file (no pack installed — run: bp lang add python)"));
}

/// Check that text output names the missing packs: in place of the output when no file could be
/// analyzed, and after it when some could.
#[expect(clippy::expect_used, reason = "Integration test helper")]
fn assert_names_missing_packs(
    label: &str,
    render: impl Fn(&RepoReport, &mut Vec<u8>) -> Result<(), Error>,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    std::fs::write(root.join("main.rs"), "fn main() {}\n").expect("write rs");
    std::fs::write(root.join("script.py"), "def run():\n    return 1\n").expect("write py");
    let text = |registry: &LanguageRegistry| {
        let options = WalkOptions::new(HashSet::new());
        let report = analyze_paths(std::slice::from_ref(&root), registry, &options).expect("walk");
        let mut out = Vec::new();
        render(&report, &mut out).expect("render");
        String::from_utf8(out).expect("utf8")
    };

    assert_eq!(
        text(&LanguageRegistry::new()),
        "\
No language packs installed for files found in this directory:
  python  1 file  (.py)
  rust    1 file  (.rs)

Install with:
  bp lang add python rust
",
        "{label}"
    );

    let some = text(&support::pack_registry(&["rust"]).expect("rust pack"));
    let hint = "\nSkipped 1 Python file (no pack installed — run: bp lang add python)\n";
    assert!(some.ends_with(hint), "{label}: {some}");
    assert!(some.len() > hint.len(), "{label} should still render");
}

#[test]
fn every_report_view_names_missing_packs() {
    for view in [
        ViewMode::Overview,
        ViewMode::Files,
        ViewMode::Functions,
        ViewMode::Dirs,
    ] {
        let options = RenderOptions::new(view, OutputFormat::Text, MetricKind::Cognitive, None);
        assert_names_missing_packs(&format!("{view:?}"), |report, out| {
            render::report(report, options, out)
        });
    }
}

#[test]
fn duplicates_names_missing_packs() {
    let options = DuplicatesRenderOptions::new(OutputFormat::Text, None);
    assert_names_missing_packs("duplicates", |report, out| {
        render::duplicates(report, options, out)
    });
}

#[test]
fn init_pack_creates_valid_manifest_and_query_and_list_renders_catalog() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pack_dir = Utf8PathBuf::from_path_buf(dir.path().join("my-lang")).expect("utf8");
    let manifest_path =
        init_pack(&pack_dir, &PackName::new("my-lang").expect("pack name")).expect("init pack");

    let manifest = PackManifest::load(&manifest_path).expect("valid pack.toml");
    assert_eq!(manifest.metadata().name().as_str(), "my-lang");
    assert!(pack_dir.join("my-lang.scm").is_file());

    let empty_packs_root = Utf8Path::from_path(dir.path())
        .expect("utf8")
        .join("installed");
    let installed = inspect_installed_packs(&empty_packs_root).expect("list empty");
    assert!(installed.is_empty());

    let mut out = Vec::new();
    render::pack_list(
        &installed,
        PackListScope::Available,
        ColorPreference::Never,
        &mut out,
    )
    .expect("render available");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("rust"));
    assert!(text.contains("typescript"));
    assert!(text.contains("available"));
}

#[test]
fn resilient_pack_scanning_skips_hidden_and_reports_corrupt_packs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");

    // Leftover hidden staging & lock dirs must be ignored completely.
    std::fs::create_dir_all(root.join(".installing-abc")).expect("staging");
    std::fs::create_dir_all(root.join(".locks")).expect("locks");

    // One corrupt pack dir with invalid TOML.
    let broken = root.join("broken");
    std::fs::create_dir_all(&broken).expect("broken dir");
    std::fs::write(broken.join(PACK_MANIFEST_FILE), "not valid toml {{{{").expect("bad toml");

    // Loading into registry must NOT crash the process.
    let mut registry = LanguageRegistry::new();
    load_installed_packs(&mut registry, &root).expect("resilient load should succeed");

    // Inspection reports the corrupt pack cleanly without hidden dirs.
    let entries = inspect_installed_packs(&root).expect("inspect");
    assert_eq!(entries.len(), 1);
    assert!(matches!(entries[0], PackEntryStatus::Corrupt(_)));

    let mut out = Vec::new();
    render::pack_list(
        &entries,
        PackListScope::Installed,
        ColorPreference::Never,
        &mut out,
    )
    .expect("render list");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("broken"));
    assert!(text.contains("bp lang remove broken"));

    // `remove_pack` cleans up corrupt/receipt-less directories cleanly.
    remove_pack(&root, &PackName::new("broken").expect("pack name")).expect("remove corrupt pack");
    assert!(!broken.exists());
}

#[test]
fn receipt_supports_legacy_v0_and_rejects_future_schema_cleanly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");

    let v0_path = root.join("v0.toml");
    std::fs::write(
        &v0_path,
        "source = \"catalog:rust\"\n[libraries]\nrust = \"lib/libtree_sitter_rust.dylib\"\n",
    )
    .expect("write v0");
    let v0 = InstallMetadata::load(&v0_path).expect("v0 should load");
    assert_eq!(v0.schema_version(), 0);
    assert_eq!(
        v0.source(),
        &PackSource::Catalog(PackName::new("rust").expect("pack name"))
    );
    assert_eq!(
        v0.library_for(&LanguageSlug::new("rust")),
        Some("lib/libtree_sitter_rust.dylib")
    );

    let future_path = root.join(INSTALL_META_FILE);
    std::fs::write(
        &future_path,
        "schema_version = 99\nsource = \"catalog:rust\"\nunknown_future_field = [1, 2, 3]\n",
    )
    .expect("write future");
    let err = InstallMetadata::load(&future_path).expect_err("future schema must fail cleanly");
    assert!(matches!(
        err,
        Error::UnsupportedReceiptSchema { found: 99, .. }
    ));
    assert!(err.to_string().contains("upgrade bp"));
}

#[test]
fn receipt_records_catalog_ref_and_lang_list_shows_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");

    // A receipt written with a ref loads it back; `to_toml` writes it only when present.
    let catalog = PackSource::Catalog(PackName::new("pinned").expect("pack name"));
    let receipt_path = root.join(INSTALL_META_FILE);
    for catalog_ref in [Some("v0.1.1"), None] {
        let meta = InstallMetadata::new(
            catalog.clone(),
            catalog_ref.map(str::to_owned),
            String::from("0.1.0"),
            String::from("test-target"),
            15,
            std::collections::BTreeMap::new(),
        );
        let toml = meta.to_toml(&receipt_path, "pinned").expect("serialize");
        assert_eq!(
            toml.contains("catalog_ref"),
            catalog_ref.is_some(),
            "{toml}"
        );
        std::fs::write(&receipt_path, toml).expect("write receipt");
        let loaded = InstallMetadata::load(&receipt_path).expect("load receipt");
        assert_eq!(loaded.catalog_ref(), catalog_ref);
        assert_eq!(loaded.source(), &catalog);
    }

    // `bp lang list` appends the ref to a catalog source, and leaves receipts without one alone.
    let packs = root.join("packs");
    for (name, receipt) in [
        (
            "pinned",
            "schema_version = 1\nsource = \"catalog:pinned\"\ncatalog_ref = \"v0.1.1\"\n",
        ),
        (
            "unpinned",
            "schema_version = 1\nsource = \"catalog:unpinned\"\n",
        ),
    ] {
        let pack_dir = packs.join(name);
        init_pack(&pack_dir, &PackName::new(name).expect("pack name")).expect("init pack");
        std::fs::write(pack_dir.join(INSTALL_META_FILE), receipt).expect("write receipt");
    }
    let installed = list_installed_packs(&packs).expect("list packs");
    let refs: Vec<_> = installed
        .iter()
        .map(|pack| (pack.name().as_str(), pack.catalog_ref()))
        .collect();
    assert_eq!(refs, [("pinned", Some("v0.1.1")), ("unpinned", None)]);

    let mut out = Vec::new();
    render::pack_list(
        &inspect_installed_packs(&packs).expect("inspect"),
        PackListScope::Installed,
        ColorPreference::Never,
        &mut out,
    )
    .expect("render list");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("catalog:pinned@v0.1.1"), "{text}");
    assert!(text.contains("catalog:unpinned\n"), "{text}");
}

/// Path to the Lua grammar library compiled for the shared test packs.
#[expect(clippy::expect_used, reason = "Integration test helper")]
fn compiled_lua_library() -> Utf8PathBuf {
    support::pack_registry(&["lua"]).expect("lua pack");
    let compiled = support::test_packs_root().join("lua");
    let receipt = InstallMetadata::load(&compiled.join(INSTALL_META_FILE)).expect("lua receipt");
    compiled.join(
        receipt
            .library_for(&LanguageSlug::new("lua"))
            .expect("lua library"),
    )
}

/// Write a Lua pack that reuses an already compiled grammar, so installing it needs no compiler.
#[expect(clippy::expect_used, reason = "Integration test helper")]
fn write_prebuilt_lua_pack(dir: &Utf8Path, name: &str, version: &str, library: &Utf8Path) {
    std::fs::create_dir_all(dir).expect("create pack dir");
    let repo_lua = Utf8Path::new(env!("CARGO_MANIFEST_DIR")).join("langs/lua");
    std::fs::copy(repo_lua.join("lua.scm"), dir.join("lua.scm")).expect("copy query");
    std::fs::write(
        dir.join(PACK_MANIFEST_FILE),
        format!(
            "[pack]\nname = \"{name}\"\nversion = \"{version}\"\nformat = 1\n\n\
             [languages.lua]\nname = \"Lua\"\nextensions = [\"lua\"]\nquery = \"lua.scm\"\n\
             grammar = '{library}'\n"
        ),
    )
    .expect("write pack.toml");
}

/// Run `bp` in `cwd` with its packs, registry, and cache under `root`, and return its stdout.
#[expect(clippy::expect_used, reason = "Integration test helper")]
fn run_bp(root: &Utf8Path, cwd: &Utf8Path, args: &[&str]) -> String {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_bp"))
        .args(args)
        .current_dir(cwd)
        .env("BP_LANGS_DIR", root.join("packs"))
        .env("BP_LANG_REGISTRY", root.join("registry"))
        .env("BP_CACHE_DIR", root.join("cache"))
        .output()
        .expect("run bp");
    assert!(
        output.status.success(),
        "bp {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

#[test]
fn pack_names_ignore_same_named_cwd_dir_and_path_flag_installs_it() {
    let library = compiled_lua_library();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let packs = root.join("packs");
    write_prebuilt_lua_pack(&root.join("registry").join("lua"), "lua", "0.1.0", &library);
    // An unrelated `lua/` directory where `bp lang update` runs.
    let work = root.join("work");
    write_prebuilt_lua_pack(&work.join("lua"), "lua", "9.9.9-shadow", &library);

    let bp = |cwd: &Utf8Path, args: &[&str]| {
        run_bp(&root, cwd, args);
    };
    let installed_lua = || {
        let installed = list_installed_packs(&packs).expect("list packs");
        assert_eq!(installed.len(), 1);
        (
            installed[0].version().to_owned(),
            installed[0].source().cloned(),
            installed[0].catalog_ref().map(str::to_owned),
        )
    };
    // A `BP_LANG_REGISTRY` install isn't from the official registry, so it records no ref.
    let catalog_lua = (
        "0.1.0".to_owned(),
        Some(PackSource::Catalog(
            PackName::new("lua").expect("pack name"),
        )),
        None,
    );

    bp(&work, &["lang", "add", "lua"]);
    assert_eq!(installed_lua(), catalog_lua);
    bp(&work, &["lang", "update", "lua", "--reinstall"]);
    assert_eq!(installed_lua(), catalog_lua);

    // `--path` installs the directory.
    bp(&work, &["lang", "add", "--path", "./lua"]);
    assert_eq!(installed_lua().0, "9.9.9-shadow");
}

#[test]
fn mixed_case_manifest_name_installs_and_updates_under_lowercase_name() {
    let library = compiled_lua_library();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let source = root.join("src-lua");
    write_prebuilt_lua_pack(&source, "Lua", "0.1.0", &library);
    let packs = root.join("packs");

    install_pack(&packs, PackSource::Path(source)).expect("install mixed-case pack");
    let lua = PackName::new("lua").expect("pack name");
    let updated = update_packs(&packs, std::slice::from_ref(&lua), ReinstallMode::IfNeeded)
        .expect("update by lowercase name");

    assert_eq!(updated[0].name(), &lua);
    let installed = list_installed_packs(&packs).expect("list packs");
    assert_eq!(installed[0].name(), &lua);
}

#[test]
fn git_url_canonicalization_and_cache_maintenance_preserve_markers_and_locks() {
    assert_eq!(
        canonicalize_repo_url("https://user:secret@GitHub.com/Tree-Sitter/Tree-Sitter-Rust.git/"),
        "https://github.com/tree-sitter/tree-sitter-rust"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let cache = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    ensure_cachedir_tag(&cache);
    ensure_gitignore(&cache);
    let lock = LockedFile::acquire(&cache.join(".lock"), LockMode::Shared, "test").expect("lock");
    drop(lock);

    std::fs::create_dir_all(cache.join(GIT_CACHE_BUCKET).join("db")).expect("active bucket");
    std::fs::create_dir_all(cache.join("git-v99-old")).expect("obsolete bucket");

    let pruned = maintain_cache(&cache, CacheMaintenance::Prune).expect("prune");
    assert_eq!(pruned.removed_entries(), 1);
    assert!(cache.join(GIT_CACHE_BUCKET).is_dir());
    assert!(!cache.join("git-v99-old").exists());
    assert!(cache.join(".lock").is_file());
    assert!(cache.join("CACHEDIR.TAG").is_file());
    assert!(cache.join(".gitignore").is_file());

    let cleaned = maintain_cache(&cache, CacheMaintenance::Clean).expect("clean");
    assert_eq!(cleaned.removed_entries(), 1);
    assert!(!cache.join(GIT_CACHE_BUCKET).exists());
    assert!(cache.join(".lock").is_file());
    assert!(cache.join("CACHEDIR.TAG").is_file());
}

#[test]
fn rm_rf_clears_readonly_files_without_following_symlinks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");

    let victim = root.join("victim");
    std::fs::create_dir_all(&victim).expect("victim dir");
    let ro_file = victim.join("pack.idx");
    std::fs::write(&ro_file, b"readonly").expect("write");
    let mut perms = std::fs::metadata(&ro_file).expect("meta").permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&ro_file, perms).expect("set readonly");

    // External target pointed to by a symlink inside `victim` must survive `rm_rf`.
    let outside = root.join("outside.txt");
    std::fs::write(&outside, b"keep me").expect("write outside");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.as_std_path(), victim.join("link.txt").as_std_path())
        .expect("symlink");

    rm_rf(&victim).expect("rm_rf should succeed on readonly files");
    assert!(!victim.exists());
    assert!(outside.is_file());
}

/// Write a minimal one-language manifest whose `[pack]` table carries `format_line`.
#[expect(clippy::expect_used, reason = "Integration test helper")]
fn write_manifest_with_format(dir: &Utf8Path, format_line: &str) -> Utf8PathBuf {
    std::fs::create_dir_all(dir).expect("create pack dir");
    let path = dir.join(PACK_MANIFEST_FILE);
    std::fs::write(
        &path,
        format!(
            "[pack]\nname = \"demo\"\nversion = \"0.1.0\"\n{format_line}\n\n\
             [languages.demo]\nextensions = [\"demo\"]\nquery = \"demo.scm\"\n\
             grammar = \"lib/demo.so\"\n"
        ),
    )
    .expect("write pack.toml");
    path
}

#[test]
fn pack_format_is_required_and_bounded_by_what_bp_supports() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");

    let current = write_manifest_with_format(
        &root.join("current"),
        &format!("format = {SUPPORTED_PACK_FORMAT}"),
    );
    let manifest = PackManifest::load(&current).expect("supported format loads");
    assert_eq!(manifest.metadata().format(), SUPPORTED_PACK_FORMAT);

    let missing = write_manifest_with_format(&root.join("missing"), "");
    let err = PackManifest::load(&missing).expect_err("format is required");
    assert!(err.to_string().contains("format"), "{err}");

    let zero = write_manifest_with_format(&root.join("zero"), "format = 0");
    let err = PackManifest::load(&zero).expect_err("format 0 is invalid");
    assert!(matches!(err, Error::InvalidPackManifest { .. }), "{err}");

    let newer = SUPPORTED_PACK_FORMAT + 1;
    let future = write_manifest_with_format(&root.join("future"), &format!("format = {newer}"));
    let err = PackManifest::load(&future).expect_err("a newer format must fail cleanly");
    assert!(
        matches!(err, Error::UnsupportedPackFormat { found, .. } if found == newer),
        "{err}"
    );
    assert!(err.to_string().contains("upgrade bp"), "{err}");
}

#[test]
fn every_official_pack_declares_the_supported_format() {
    let langs = Utf8Path::new(env!("CARGO_MANIFEST_DIR")).join("langs");
    for pack in Catalog::embedded().packs() {
        let manifest = PackManifest::load(&langs.join(pack.name()).join(PACK_MANIFEST_FILE))
            .expect("official manifest loads");
        let format = manifest.metadata().format();
        assert!(
            (1..=SUPPORTED_PACK_FORMAT).contains(&format),
            "{} declared unsupported format {format}",
            pack.name()
        );
        for required in pack.requires() {
            assert!(
                Catalog::embedded().find(required).is_some(),
                "{} requires unknown official pack `{required}`",
                pack.name()
            );
        }
    }
    assert_eq!(
        Catalog::embedded()
            .find("svelte")
            .map(backpressure::pack::CatalogPack::requires),
        Some(["javascript", "typescript"].map(String::from).as_slice())
    );
}

#[test]
fn unknown_capture_names_fail_install_but_underscore_helpers_are_allowed() {
    let library = compiled_lua_library();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let packs = root.join("packs");

    let helper = root.join("helper");
    write_prebuilt_lua_pack(&helper, "lua", "0.1.0", &library);
    let mut query = std::fs::read_to_string(helper.join("lua.scm")).expect("read query");
    query.push_str("\n(identifier) @_helper\n");
    std::fs::write(helper.join("lua.scm"), &query).expect("write query");
    install_pack(&packs, PackSource::Path(helper)).expect("`_` helper captures are allowed");

    let unknown = root.join("unknown");
    write_prebuilt_lua_pack(&unknown, "lua", "0.2.0", &library);
    query.push_str("(identifier) @branch.guard\n");
    std::fs::write(unknown.join("lua.scm"), &query).expect("write query");
    let err = install_pack(&packs, PackSource::Path(unknown)).expect_err("unknown capture");
    assert!(
        matches!(&err, Error::UnknownCapture { capture, .. } if capture == "branch.guard"),
        "{err}"
    );
    assert!(err.to_string().contains("`@branch.guard`"), "{err}");

    // The failed install left the earlier one in place.
    let installed = list_installed_packs(&packs).expect("list packs");
    assert_eq!(installed[0].version(), "0.1.0");
}

#[test]
fn reinstalls_name_what_changed_in_the_pack() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let packs = root.join("packs");
    let source = root.join("lua");
    let repo_lua = Utf8Path::new(env!("CARGO_MANIFEST_DIR")).join("langs/lua");
    std::fs::create_dir_all(&source).expect("create pack dir");
    for file in [PACK_MANIFEST_FILE, "lua.scm"] {
        std::fs::copy(repo_lua.join(file), source.join(file)).expect("copy pack file");
    }
    let install = || install_pack(&packs, PackSource::Path(source.clone())).expect("install");
    let stale = |reason| InstallAction::Reinstalled(ReinstallReason::Stale(reason));
    let lua = LanguageSlug::new("lua");

    assert_eq!(install().action(), &InstallAction::Installed);
    assert_eq!(install().action(), &InstallAction::AlreadyUpToDate);

    let query = std::fs::read_to_string(source.join("lua.scm")).expect("read query");
    std::fs::write(source.join("lua.scm"), format!("{query}\n; edited\n")).expect("edit query");
    let edited = install();
    assert_eq!(
        edited.action(),
        &stale(StaleReason::QueryChanged(lua.clone()))
    );
    assert_eq!(
        StaleReason::QueryChanged(lua).to_string(),
        "query for lua changed"
    );

    let manifest = std::fs::read_to_string(source.join(PACK_MANIFEST_FILE)).expect("read");
    // Any manifest edit reinstalls, even without a version bump.
    std::fs::write(
        source.join(PACK_MANIFEST_FILE),
        format!("{manifest}\n# edited without a version bump\n"),
    )
    .expect("edit manifest");
    assert_eq!(install().action(), &stale(StaleReason::ManifestChanged));

    let installed_version = install().version().to_owned();
    let bumped = manifest.replacen(
        &format!("version = \"{installed_version}\""),
        "version = \"99.0.0\"",
        1,
    );
    std::fs::write(source.join(PACK_MANIFEST_FILE), bumped).expect("bump version");
    let bumped = install();
    assert_eq!(
        bumped.action(),
        &stale(StaleReason::PackVersion {
            installed: installed_version.clone(),
            source: "99.0.0".to_owned(),
        })
    );
    assert_eq!(
        ReinstallReason::Stale(StaleReason::PackVersion {
            installed: installed_version.clone(),
            source: "99.0.0".to_owned(),
        })
        .to_string(),
        format!("pack version {installed_version} -> 99.0.0")
    );

    let forced = install_packs_parallel(
        &packs,
        &[PackSource::Path(source.clone())],
        ReinstallMode::Force,
    )
    .expect("forced reinstall");
    assert_eq!(
        forced[0].action(),
        &InstallAction::Reinstalled(ReinstallReason::Requested)
    );
}

#[test]
fn lang_update_says_why_it_reinstalled_each_pack() {
    let library = compiled_lua_library();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let packs = root.join("packs");
    let source = root.join("lua");
    write_prebuilt_lua_pack(&source, "lua", "0.1.0", &library);

    let bp = |args: &[&str]| run_bp(&root, &root, args);
    let dest = packs.join("lua");

    assert_eq!(
        bp(&["lang", "add", "--path", source.as_str()]),
        format!("Installed pack `lua` v0.1.0 (lua) -> {dest}\n")
    );
    assert_eq!(
        bp(&["lang", "update"]),
        format!(
            "Updated pack `lua` v0.1.0 (lua) -> {dest} (prebuilt grammar for lua always reinstalls)\n"
        )
    );
    assert_eq!(
        bp(&["lang", "update", "--reinstall"]),
        format!("Updated pack `lua` v0.1.0 (lua) -> {dest} (reinstall requested)\n")
    );
}
