use std::collections::HashSet;
use std::process::Command;

use backpressure::diff::DiffStatus;
use backpressure::diff::analyze_diff;
use backpressure::metrics::MetricKind;
use backpressure::metrics::TestInclusion;
use backpressure::report::OutputFormat;
use backpressure::report::RenderOptions;
use backpressure::report::ViewMode;
use backpressure::report::render_diff;
use backpressure::walk::WalkOptions;
use camino::Utf8PathBuf;

#[path = "support/registry.rs"]
mod support;

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn git(dir: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .expect("git should run");
    assert!(status.success(), "git {args:?} failed");
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn init_sample_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);

    std::fs::write(
        root.join("cost.rs"),
        r"
fn unchanged(x: i32) -> i32 {
    x + 1
}

fn cost(paid: bool, in_stock: bool, express: bool) -> i32 {
    if paid {
        if in_stock {
            if express { 20 } else { 5 }
        } else {
            0
        }
    } else {
        0
    }
}

fn old_helper(x: i32) -> i32 {
    if x > 0 { 1 } else { 0 }
}
",
    )
    .expect("write initial cost.rs");

    git(root, &["add", "cost.rs"]);
    git(root, &["commit", "-m", "initial"]);

    // Refactor `cost` (cognitive 9 -> 4), remove `old_helper` (-2), add `new_fn` (+3).
    std::fs::write(
        root.join("cost.rs"),
        r"
fn unchanged(x: i32) -> i32 {
    x + 1
}

fn cost(paid: bool, in_stock: bool, express: bool) -> i32 {
    if !paid || !in_stock {
        return 0;
    }
    if express { 20 } else { 5 }
}
",
    )
    .expect("write refactored cost.rs");

    std::fs::write(
        root.join("extra.rs"),
        r"
fn new_fn(a: bool, b: bool) -> i32 {
    if a {
        if b {
            return 1;
        }
    }
    0
}
",
    )
    .expect("write untracked extra.rs");

    dir
}

#[test]
fn diff_reports_added_changed_and_removed_functions() {
    let dir = init_sample_repo();
    let root = dir.path();

    let registry = support::pack_registry(&["rust"]).expect("rust pack");
    let root_utf8 = Utf8PathBuf::from_path_buf(root.to_path_buf()).expect("utf8 path");
    let options = WalkOptions::new(HashSet::new(), TestInclusion::Exclude);

    let report = analyze_diff(&[root_utf8], "HEAD", &registry, &options).expect("diff should work");

    assert_eq!(report.summary().files_changed(), 2);
    assert_eq!(report.summary().added(), 1);
    assert_eq!(report.summary().changed(), 1);
    assert_eq!(report.summary().removed(), 1);
    assert_eq!(report.summary().cognitive_added(), 3);
    assert_eq!(report.summary().cognitive_removed(), 7);
    assert_eq!(report.summary().cognitive_net(), -4);

    let sorted = report.sorted_functions(MetricKind::Cognitive);
    assert_eq!(sorted.len(), 3);
    // Worst regression / highest cognitive delta first: `new_fn` (+3), then `old_helper` (-2), then `cost` (-5).
    assert_eq!(sorted[0].name(), "new_fn");
    assert_eq!(sorted[0].status(), DiffStatus::Added);
    assert_eq!(sorted[0].cognitive_delta(), 3);

    assert_eq!(sorted[1].name(), "old_helper");
    assert_eq!(sorted[1].status(), DiffStatus::Removed);
    assert_eq!(sorted[1].cognitive_delta(), -2);

    assert_eq!(sorted[2].name(), "cost");
    assert_eq!(sorted[2].status(), DiffStatus::Changed);
    assert_eq!(sorted[2].cognitive_delta(), -5);

    let mut text = Vec::new();
    render_diff(
        &report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
            TestInclusion::Exclude,
        ),
        &mut text,
    )
    .expect("render diff text");
    let text_str = String::from_utf8(text).expect("utf8");
    assert!(text_str.contains("Diff vs HEAD"));
    assert!(text_str.contains("9->4 (-5)"));
    assert!(text_str.contains("new_fn"));
    assert!(!text_str.contains("unchanged"));

    let mut json = Vec::new();
    render_diff(
        &report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
            TestInclusion::Exclude,
        ),
        &mut json,
    )
    .expect("render diff json");
    let parsed: serde_json::Value = serde_json::from_slice(&json).expect("valid json");
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["summary"]["cognitive_net"], -4);
}
