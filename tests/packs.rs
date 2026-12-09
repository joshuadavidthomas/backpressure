use std::collections::HashSet;

use backpressure::lang::LanguageRegistry;
use backpressure::metrics::MetricKind;
use backpressure::metrics::TestInclusion;
use backpressure::pack::Catalog;
use backpressure::pack::PACK_MANIFEST_FILE;
use backpressure::pack::PackManifest;
use backpressure::pack::install::init_pack;
use backpressure::pack::list_installed_packs;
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
    let installed = list_installed_packs(&empty_packs_root).expect("list empty");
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
