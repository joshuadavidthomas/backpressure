use std::collections::HashSet;
use std::process::Command;

use backpressure::churn::HOTSPOT_SCORE_FORMULA;
use backpressure::churn::HotspotSort;
use backpressure::churn::analyze_hotspots;
use backpressure::render;
use backpressure::render::HotspotsRenderOptions;
use backpressure::render::OutputFormat;
use backpressure::walk::WalkOptions;
use camino::Utf8PathBuf;

#[path = "support/registry.rs"]
mod support;

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn git(dir: &std::path::Path, args: &[&str], env: &[(&str, &str)]) {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (key, val) in env {
        cmd.env(key, val);
    }
    let status = cmd.status().expect("git should run");
    assert!(status.success(), "git {args:?} failed");
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn init_hotspots_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    git(root, &["init", "-b", "main"], &[]);
    git(root, &["config", "user.email", "test@example.com"], &[]);
    git(root, &["config", "user.name", "Test"], &[]);

    // 1. Old complex file committed far in the past (outside 90d window): max_cognitive = 10.
    std::fs::write(
        root.join("cold_complex.rs"),
        r"
pub fn ancient_maze(a: bool, b: bool, c: bool, d: bool) -> i32 {
    if a {
        if b {
            if c {
                if d {
                    return 4;
                }
                return 3;
            }
            return 2;
        }
        return 1;
    }
    0
}
",
    )
    .expect("write cold_complex.rs");
    git(root, &["add", "cold_complex.rs"], &[]);
    let old_date = &[
        ("GIT_AUTHOR_DATE", "2020-01-15T12:00:00Z"),
        ("GIT_COMMITTER_DATE", "2020-01-15T12:00:00Z"),
    ];
    git(root, &["commit", "-m", "add cold_complex.rs"], old_date);

    // 2. High-churn complex file: 4 recent commits, max_cognitive = 6 -> hotspot_score = 24.
    for iter in 1..=4 {
        std::fs::write(
            root.join("hot_complex.rs"),
            format!(
                r"
pub fn hot_engine(a: bool, b: bool, c: bool) -> i32 {{
    // revision {iter}
    if a {{
        if b {{
            if c {{
                return {iter};
            }}
            return 2;
        }}
        return 1;
    }}
    0
}}
"
            ),
        )
        .expect("write hot_complex.rs");
        git(root, &["add", "hot_complex.rs"], &[]);
        git(
            root,
            &["commit", "-m", &format!("edit hot_complex #{iter}")],
            &[],
        );
    }

    // 3. High-churn simple file: 6 recent commits, max_cognitive = 0 -> hotspot_score = 0.
    for iter in 1..=6 {
        std::fs::write(
            root.join("hot_simple.rs"),
            format!(
                r"
pub fn simple_value() -> i32 {{
    {iter}
}}
"
            ),
        )
        .expect("write hot_simple.rs");
        git(root, &["add", "hot_simple.rs"], &[]);
        git(
            root,
            &["commit", "-m", &format!("edit hot_simple #{iter}")],
            &[],
        );
    }

    dir
}

#[test]
fn hotspots_ranks_churn_weighted_files_and_supports_since_sort_and_json() {
    let dir = init_hotspots_repo();
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let registry = support::pack_registry(&["rust"]).expect("rust pack");
    let options = WalkOptions::new(HashSet::new());

    // Default 90d window: cold_complex.rs has 0 commits, hot_complex.rs has 4, hot_simple.rs has 6.
    let report = analyze_hotspots(std::slice::from_ref(&root), "90d", &registry, &options)
        .expect("analyze hotspots");
    assert_eq!(report.since(), "90d");
    assert_eq!(report.git_since(), "90 days ago");
    assert_eq!(report.files(), 3);

    // Default hotspot ranking (`commits * max_cognitive`):
    // 1. hot_complex.rs (4 * 6 = 24)
    // 2. hot_simple.rs (6 * 0 = 0, higher commits tie-break)
    // 3. cold_complex.rs (0 * 10 = 0)
    let by_hotspot = report.sorted_hotspots(HotspotSort::Hotspot);
    assert_eq!(by_hotspot[0].path().as_str(), "hot_complex.rs");
    assert_eq!(by_hotspot[0].commits(), 4);
    assert_eq!(by_hotspot[0].max_cognitive(), 6);
    assert_eq!(by_hotspot[0].hotspot_score(), 24);
    assert_eq!(by_hotspot[1].path().as_str(), "hot_simple.rs");
    assert_eq!(by_hotspot[1].commits(), 6);
    assert_eq!(by_hotspot[1].hotspot_score(), 0);
    assert_eq!(by_hotspot[2].path().as_str(), "cold_complex.rs");
    assert_eq!(by_hotspot[2].commits(), 0);
    assert_eq!(by_hotspot[2].max_cognitive(), 10);
    assert_eq!(by_hotspot[2].hotspot_score(), 0);

    // `--sort churn`: hot_simple.rs (6) > hot_complex.rs (4) > cold_complex.rs (0).
    let by_churn: Vec<&str> = report
        .sorted_hotspots(HotspotSort::Churn)
        .iter()
        .map(|h| h.path().as_str())
        .collect();
    assert_eq!(
        by_churn,
        vec!["hot_simple.rs", "hot_complex.rs", "cold_complex.rs"]
    );

    // `--sort cognitive`: cold_complex.rs (10) > hot_complex.rs (6) > hot_simple.rs (0).
    let by_cognitive: Vec<&str> = report
        .sorted_hotspots(HotspotSort::Cognitive)
        .iter()
        .map(|h| h.path().as_str())
        .collect();
    assert_eq!(
        by_cognitive,
        vec!["cold_complex.rs", "hot_complex.rs", "hot_simple.rs"]
    );

    // Wider `--since` window includes the 2020 commit on cold_complex.rs (1 * 10 = 10).
    let wide = analyze_hotspots(&[root], "2019-01-01", &registry, &options).expect("wide hotspots");
    let wide_sorted = wide.sorted_hotspots(HotspotSort::Hotspot);
    assert_eq!(wide_sorted[0].path().as_str(), "hot_complex.rs");
    assert_eq!(wide_sorted[0].hotspot_score(), 24);
    assert_eq!(wide_sorted[1].path().as_str(), "cold_complex.rs");
    assert_eq!(wide_sorted[1].commits(), 1);
    assert_eq!(wide_sorted[1].hotspot_score(), 10);
    assert_eq!(wide_sorted[2].path().as_str(), "hot_simple.rs");

    // Verify aligned text table output.
    let mut text_buf = Vec::new();
    render::hotspots(
        &report,
        HotspotsRenderOptions::new(OutputFormat::Text, HotspotSort::Hotspot, Some(2)),
        &mut text_buf,
    )
    .expect("render hotspots text");
    let text = String::from_utf8(text_buf).expect("utf8");
    assert!(text.contains("Hotspots (since 90d, 3 files, score = commits * max_cognitive)"));
    assert!(text.contains("score"));
    assert!(text.contains("commits"));
    assert!(text.contains("max_cog"));
    assert!(text.contains("tot_cog"));
    assert!(text.contains("max_nest"));
    assert!(text.contains("lines"));
    assert!(text.contains("hot_complex.rs"));
    assert!(text.contains("hot_simple.rs"));
    assert!(
        !text.contains("cold_complex.rs"),
        "--top 2 should truncate 3rd row"
    );

    // Verify structured JSON output.
    let mut json_buf = Vec::new();
    render::hotspots(
        &report,
        HotspotsRenderOptions::new(OutputFormat::Json, HotspotSort::Hotspot, None),
        &mut json_buf,
    )
    .expect("render hotspots json");
    let parsed: serde_json::Value = serde_json::from_slice(&json_buf).expect("valid json");
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["since"], "90d");
    assert_eq!(parsed["git_since"], "90 days ago");
    assert_eq!(parsed["score_formula"], HOTSPOT_SCORE_FORMULA);
    assert_eq!(parsed["files"], 3);
    assert_eq!(parsed["hotspots"][0]["path"], "hot_complex.rs");
    assert_eq!(parsed["hotspots"][0]["hotspot_score"], 24);
    assert_eq!(parsed["hotspots"][0]["commits"], 4);
}

#[test]
fn cli_hotspots_json_and_sort_flags_work_end_to_end() {
    let dir = init_hotspots_repo();
    // Ensure the rust pack is installed in the test packs dir before invoking the CLI binary.
    let _registry = support::pack_registry(&["rust"]).expect("rust pack");
    let packs_root = support::test_packs_root();

    let output = Command::new(env!("CARGO_BIN_EXE_bp"))
        .current_dir(dir.path())
        .env("BP_LANGS_DIR", packs_root.as_str())
        .args(["hotspots", "--since", "90d", "--sort", "churn", "--json"])
        .output()
        .expect("run bp hotspots");

    assert!(
        output.status.success(),
        "bp hotspots failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("valid hotspots json");
    assert_eq!(parsed["hotspots"][0]["path"], "hot_simple.rs");
    assert_eq!(parsed["hotspots"][0]["commits"], 6);
}

/// Run `bp hotspots` in `dir` with the packs in `packs_dir`, requiring exit status 0.
#[expect(clippy::expect_used, reason = "Integration test helper")]
fn bp_hotspots(dir: &std::path::Path, packs_dir: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_bp"))
        .current_dir(dir)
        .env("BP_LANGS_DIR", packs_dir)
        .arg("hotspots")
        .args(args)
        .output()
        .expect("run bp hotspots");
    assert!(
        output.status.success(),
        "bp hotspots failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf8")
}

#[test]
fn hotspots_without_packs_names_the_packs_to_install() {
    let dir = init_hotspots_repo();
    std::fs::write(dir.path().join("script.py"), "def run():\n    return 1\n").expect("write py");
    let no_packs = tempfile::tempdir().expect("tempdir");

    assert_eq!(
        bp_hotspots(dir.path(), no_packs.path(), &[]),
        "\
No language packs installed for files found in this directory:
  rust    3 files  (.rs)
  python  1 file   (.py)

Install with:
  bp lang add rust python
"
    );
    let json: serde_json::Value =
        serde_json::from_str(&bp_hotspots(dir.path(), no_packs.path(), &["--json"]))
            .expect("valid json");
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["files"], 0);
    assert_eq!(
        json["uninstalled_packs"],
        serde_json::json!([
            { "pack": "rust", "display": "Rust", "files": 3, "extensions": ["rs"] },
            { "pack": "python", "display": "Python", "files": 1, "extensions": ["py"] },
        ])
    );
}

#[test]
fn hotspots_with_some_packs_adds_a_skipped_line() {
    let dir = init_hotspots_repo();
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let registry = support::pack_registry(&["rust"]).expect("rust pack");
    let options = WalkOptions::new(HashSet::new());
    let render = |format: OutputFormat| {
        let report = analyze_hotspots(std::slice::from_ref(&root), "90d", &registry, &options)
            .expect("analyze hotspots");
        let mut out = Vec::new();
        render::hotspots(
            &report,
            HotspotsRenderOptions::new(format, HotspotSort::Hotspot, None),
            &mut out,
        )
        .expect("render hotspots");
        String::from_utf8(out).expect("utf8")
    };

    assert!(!render(OutputFormat::Text).contains("bp lang add"));
    assert!(!render(OutputFormat::Json).contains("uninstalled_packs"));

    std::fs::write(root.join("script.py"), "def run():\n    return 1\n").expect("write py");
    let text = render(OutputFormat::Text);
    assert!(text.starts_with("Hotspots (since 90d, 3 files"), "{text}");
    assert!(
        text.ends_with("\n\nSkipped 1 Python file (no pack installed — run: bp lang add python)\n"),
        "{text}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&render(OutputFormat::Json)).expect("valid json");
    assert_eq!(json["files"], 3);
    assert_eq!(json["uninstalled_packs"][0]["pack"], "python");
}
