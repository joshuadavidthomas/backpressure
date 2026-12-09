use std::collections::HashSet;

use backpressure::error::Error;
use backpressure::fs::LockMode;
use backpressure::fs::LockedFile;
use backpressure::fs::ensure_cachedir_tag;
use backpressure::fs::ensure_gitignore;
use backpressure::fs::rm_rf;
use backpressure::lang::LanguageRegistry;
use backpressure::metrics::MetricKind;
use backpressure::metrics::TestInclusion;
use backpressure::pack::Catalog;
use backpressure::pack::INSTALL_META_FILE;
use backpressure::pack::InstallMetadata;
use backpressure::pack::PACK_MANIFEST_FILE;
use backpressure::pack::PackEntryStatus;
use backpressure::pack::PackManifest;
use backpressure::pack::git::GIT_CACHE_BUCKET;
use backpressure::pack::git::canonicalize_repo_url;
use backpressure::pack::inspect_installed_packs;
use backpressure::pack::install::CacheMaintenance;
use backpressure::pack::install::init_pack;
use backpressure::pack::install::maintain_cache;
use backpressure::pack::install::remove_pack;
use backpressure::pack::load_installed_packs;
use backpressure::report::ColorPreference;
use backpressure::report::OutputFormat;
use backpressure::report::PackListScope;
use backpressure::report::RenderOptions;
use backpressure::report::ViewMode;
use backpressure::report::render;
use backpressure::report::render_pack_list;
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
    assert_eq!(
        catalog
            .find("ts")
            .map(backpressure::pack::CatalogPack::name),
        Some("typescript")
    );
    assert_eq!(
        catalog
            .pack_for_extension("rs")
            .map(backpressure::pack::CatalogPack::name),
        Some("rust")
    );
    assert_eq!(
        catalog
            .pack_for_extension("tsx")
            .map(backpressure::pack::CatalogPack::name),
        Some("typescript")
    );
    for (ext, expected) in [
        ("cs", "csharp"),
        ("php", "php"),
        ("ex", "elixir"),
        ("exs", "elixir"),
        ("kt", "kotlin"),
        ("kts", "kotlin"),
        ("sh", "bash"),
        ("bash", "bash"),
        ("scala", "scala"),
        ("sc", "scala"),
        ("hs", "haskell"),
        ("jl", "julia"),
        ("ml", "ocaml"),
        ("lua", "lua"),
        ("dart", "dart"),
        ("baml", "baml"),
    ] {
        assert_eq!(
            catalog
                .pack_for_extension(ext)
                .map(backpressure::pack::CatalogPack::name),
            Some(expected),
            "extension .{ext} should map to pack `{expected}`"
        );
    }
    for (alias, expected) in [
        ("cs", "csharp"),
        ("c#", "csharp"),
        ("ex", "elixir"),
        ("kt", "kotlin"),
        ("sh", "bash"),
        ("shell", "bash"),
        ("hs", "haskell"),
        ("jl", "julia"),
        ("ml", "ocaml"),
    ] {
        assert_eq!(
            catalog
                .find(alias)
                .map(backpressure::pack::CatalogPack::name),
            Some(expected),
            "alias `{alias}` should resolve to pack `{expected}`"
        );
    }

    let packs_root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("langs");
    for entry in catalog.packs() {
        let pack_dir = packs_root.join(entry.name());
        let manifest_path = pack_dir.join(PACK_MANIFEST_FILE);
        let manifest = PackManifest::load(&manifest_path)
            .expect("every catalog pack should have a valid pack.toml");
        assert_eq!(manifest.metadata().name(), entry.name());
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
    let options = WalkOptions::new(HashSet::new(), TestInclusion::Exclude);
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
        TestInclusion::Exclude,
    );
    render(&report, render_opts, &mut out).expect("render text");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("No language packs installed"));
    assert!(text.contains("bp lang add rust typescript"));

    let mut json_out = Vec::new();
    let json_opts = RenderOptions::new(
        ViewMode::Overview,
        OutputFormat::Json,
        MetricKind::Cognitive,
        None,
        TestInclusion::Exclude,
    );
    render(&report, json_opts, &mut json_out).expect("render json");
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
    let full = support::dev_registry().expect("dev registry");
    let mut rust_only = LanguageRegistry::new();
    let rust_spec = full.get("rust").expect("rust");
    let def = backpressure::lang::LanguageDefinition::new(
        String::from("rust"),
        String::from("Rust"),
        backpressure::lang::LanguageOrigin::Pack,
        rust_spec
            .compiled()
            .expect("compiled rust")
            .ts_language()
            .clone(),
        String::from(include_str!("../langs/rust/rust.scm")),
    )
    .with_extensions(vec![String::from("rs")]);
    rust_only.register(backpressure::lang::LanguageSpec::from_definition(def).expect("rust spec"));

    let options = WalkOptions::new(HashSet::new(), TestInclusion::Exclude);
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
        TestInclusion::Exclude,
    );
    render(&report, render_opts, &mut out).expect("render");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("Overview"));
    assert!(text.contains("Skipped 1 Python file (no pack installed — run: bp lang add python)"));
}

#[test]
fn init_pack_creates_valid_manifest_and_query_and_list_renders_catalog() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pack_dir = Utf8PathBuf::from_path_buf(dir.path().join("my-lang")).expect("utf8");
    let manifest_path = init_pack(&pack_dir, "my-lang").expect("init pack");

    let manifest = PackManifest::load(&manifest_path).expect("valid pack.toml");
    assert_eq!(manifest.metadata().name(), "my-lang");
    assert!(pack_dir.join("my-lang.scm").is_file());

    let empty_packs_root = Utf8Path::from_path(dir.path())
        .expect("utf8")
        .join("installed");
    let installed = inspect_installed_packs(&empty_packs_root).expect("list empty");
    assert!(installed.is_empty());

    let mut out = Vec::new();
    render_pack_list(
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
    render_pack_list(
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
    remove_pack(&root, "broken").expect("remove corrupt pack");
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
        v0.library_for("rust"),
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
