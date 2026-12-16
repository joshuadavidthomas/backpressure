use std::collections::HashSet;
use std::process::Command;

use backpressure::diff::DiffRange;
use backpressure::diff::DiffReport;
use backpressure::diff::analyze_diff;
use backpressure::dupes::DuplicationConfig;
use backpressure::lang::LanguageRegistry;
use backpressure::metrics::MetricKind;
use backpressure::render;
use backpressure::render::OutputFormat;
use backpressure::render::RenderOptions;
use backpressure::render::ViewMode;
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
fn init_git_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);
    dir
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn init_sample_repo() -> tempfile::TempDir {
    let dir = init_git_repo();
    let root = dir.path();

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
    let options = WalkOptions::new(HashSet::new());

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
    assert_eq!(sorted[0].change().label(), "added");
    assert_eq!(sorted[0].cognitive_delta(), 3);

    assert_eq!(sorted[1].name(), "old_helper");
    assert_eq!(sorted[1].change().label(), "removed");
    assert_eq!(sorted[1].cognitive_delta(), -2);

    assert_eq!(sorted[2].name(), "cost");
    assert_eq!(sorted[2].change().label(), "changed");
    assert_eq!(sorted[2].cognitive_delta(), -5);

    let render_to_string = |format: OutputFormat| {
        let mut out = Vec::new();
        render::diff(
            &report,
            RenderOptions::new(ViewMode::Overview, format, MetricKind::Cognitive, None),
            &mut out,
        )
        .expect("render diff");
        String::from_utf8(out).expect("utf8")
    };

    insta::assert_snapshot!("diff_text", render_to_string(OutputFormat::Text));
    insta::assert_snapshot!("diff_json", render_to_string(OutputFormat::Json));
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn init_branched_repo() -> tempfile::TempDir {
    let dir = init_git_repo();
    let root = dir.path();

    std::fs::write(
        root.join("shared.rs"),
        r"
fn base_fn(x: i32) -> i32 {
    if x > 0 { x } else { 0 }
}
",
    )
    .expect("write shared.rs");
    git(root, &["add", "shared.rs"]);
    git(root, &["commit", "-m", "base commit"]);

    // Branch `feature` off the base commit and add a complex function.
    git(root, &["checkout", "-b", "feature"]);
    std::fs::write(
        root.join("feature.rs"),
        r"
fn feature_work(a: bool, b: bool, c: bool) -> i32 {
    if a {
        if b {
            if c {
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
    .expect("write feature.rs");
    git(root, &["add", "feature.rs"]);
    git(root, &["commit", "-m", "add feature_work"]);

    // Advance `main` independently after the fork so `main..feature` != `main...feature`.
    git(root, &["checkout", "main"]);
    std::fs::write(
        root.join("main_only.rs"),
        r"
fn main_diverged(flag: bool, other: bool) -> i32 {
    if flag && other { 1 } else { 0 }
}
",
    )
    .expect("write main_only.rs");
    git(root, &["add", "main_only.rs"]);
    git(root, &["commit", "-m", "advance main"]);

    dir
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn render_text(report: &DiffReport) -> String {
    let mut out = Vec::new();
    render::diff(
        report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        ),
        &mut out,
    )
    .expect("render diff text");
    String::from_utf8(out).expect("utf8")
}

#[test]
fn diff_two_dot_and_three_dot_ranges_and_ignores_dirty_working_tree() {
    let dir = init_branched_repo();
    let root = dir.path();

    // Dirty the working tree with both tracked modifications and an untracked file.
    // Neither should appear when comparing committed ranges.
    std::fs::write(
        root.join("shared.rs"),
        r"
fn base_fn(x: i32) -> i32 {
    if x > 0 {
        if x > 10 {
            if x > 100 { return 100; }
            return 10;
        }
        return 1;
    }
    0
}
",
    )
    .expect("dirty shared.rs");
    std::fs::write(
        root.join("untracked_dirty.rs"),
        "fn dirty_untracked(x: bool) -> i32 { if x { 1 } else { 0 } }\n",
    )
    .expect("write untracked_dirty.rs");

    let registry = support::pack_registry(&["rust"]).expect("rust pack");
    let root_utf8 = Utf8PathBuf::from_path_buf(root.to_path_buf()).expect("utf8 path");
    let options = WalkOptions::new(HashSet::new());

    // Two-dot `main..feature` compares tree(main) directly to tree(feature):
    // sees `feature_work` added AND `main_diverged` removed, ignores dirty working tree.
    let two_dot = analyze_diff(
        std::slice::from_ref(&root_utf8),
        "main..feature",
        &registry,
        &options,
    )
    .expect("two-dot");
    assert_eq!(two_dot.base_ref(), "main");
    assert_eq!(two_dot.head_ref(), Some("feature"));
    let two_dot_names: Vec<&str> = two_dot
        .sorted_functions(MetricKind::Cognitive)
        .iter()
        .map(|f| f.name())
        .collect();
    assert_eq!(two_dot_names, vec!["feature_work", "main_diverged"]);
    assert_eq!(two_dot.summary().added(), 1);
    assert_eq!(two_dot.summary().removed(), 1);
    assert_eq!(two_dot.summary().changed(), 0);

    // Text output shows `<base>..<head>` in the header; JSON includes `head_ref`.
    let text = render_text(&two_dot);
    assert!(
        text.starts_with("Diff main..feature (2 files, 2 functions)\n"),
        "unexpected two-dot header:\n{text}"
    );

    let mut json_out = Vec::new();
    render::diff(
        &two_dot,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
        &mut json_out,
    )
    .expect("render two-dot json");
    let parsed: serde_json::Value = serde_json::from_slice(&json_out).expect("valid json");
    assert_eq!(parsed["base_ref"], "main");
    assert_eq!(parsed["head_ref"], "feature");

    // Three-dot `main...feature` compares merge-base(main, feature) to tree(feature):
    // only sees `feature_work` added; `main_diverged` on main is excluded, dirty tree ignored.
    let three_dot =
        analyze_diff(&[root_utf8], "main...feature", &registry, &options).expect("three-dot");
    assert_eq!(three_dot.base_ref(), "main");
    assert_eq!(three_dot.head_ref(), Some("feature"));
    let three_dot_names: Vec<&str> = three_dot
        .sorted_functions(MetricKind::Cognitive)
        .iter()
        .map(|f| f.name())
        .collect();
    assert_eq!(three_dot_names, vec!["feature_work"]);
    assert_eq!(three_dot.summary().added(), 1);
    assert_eq!(three_dot.summary().removed(), 0);
    assert_eq!(three_dot.summary().changed(), 0);

    // Text output keeps the three dots, so a merge-base diff is not mistaken for `main..feature`.
    let text = render_text(&three_dot);
    assert!(
        text.starts_with("Diff main...feature (1 files, 1 functions)\n"),
        "unexpected three-dot header:\n{text}"
    );
}

#[test]
fn diff_json_names_the_range_and_the_merge_base_it_compared() {
    let dir = init_branched_repo();
    let registry = support::pack_registry(&["rust"]).expect("rust pack");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let options = WalkOptions::new(HashSet::new());
    let fork_point = Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["rev-parse", "main~1"])
        .output()
        .expect("git rev-parse");
    let fork_point = String::from_utf8(fork_point.stdout).expect("utf8");

    let cases = [
        ("main", DiffRange::WorkingTree, None),
        ("main..feature", DiffRange::TwoDot, None),
        (
            "main...feature",
            DiffRange::ThreeDot,
            Some(fork_point.trim()),
        ),
    ];
    for (spec, range, merge_base) in cases {
        let report =
            analyze_diff(std::slice::from_ref(&root), spec, &registry, &options).expect("diff");
        assert_eq!(report.range(), range, "{spec}");
        assert_eq!(report.merge_base(), merge_base, "{spec}");

        let mut out = Vec::new();
        let json_options = RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        );
        render::diff(&report, json_options, &mut out).expect("render diff json");
        let json: serde_json::Value = serde_json::from_slice(&out).expect("valid json");
        let expected_range = serde_json::to_value(range).expect("range json");
        assert_eq!(json["range"], expected_range, "{spec}");
        assert_eq!(json["merge_base"].as_str(), merge_base, "{spec}");
    }
}

#[test]
fn diff_commit_range_detects_duplicates_against_untouched_files_at_head() {
    let dir = init_git_repo();
    let root = dir.path();

    let duplicated_body = r"    let normalized = input.trim().to_ascii_lowercase();
    let mut score = 0usize;
    for part in normalized.split(':') {
        if !part.is_empty() && part != skip_tag {
            score += part.len() * 3 + 1;
        }
    }
    score";

    std::fs::write(
        root.join("untouched.rs"),
        format!(
            "pub fn existing_calc(input: &str, skip_tag: &str) -> usize {{\n{duplicated_body}\n}}\n"
        ),
    )
    .expect("write untouched.rs");
    std::fs::write(
        root.join("target.rs"),
        "pub fn original(x: usize) -> usize { x + 1 }\n",
    )
    .expect("write target.rs");
    git(root, &["add", "untouched.rs", "target.rs"]);
    git(root, &["commit", "-m", "initial"]);

    // On `feature`, copy-paste the block from `untouched.rs` into `target.rs`.
    git(root, &["checkout", "-b", "feature"]);
    std::fs::write(
        root.join("target.rs"),
        format!(
            "pub fn original(x: usize) -> usize {{ x + 1 }}\n\n\
             pub fn copied_calc(input: &str, skip_tag: &str) -> usize {{\n{duplicated_body}\n}}\n"
        ),
    )
    .expect("write copied target.rs");
    git(root, &["add", "target.rs"]);
    git(root, &["commit", "-m", "copy calc into target.rs"]);

    // Switch back to `main` and overwrite `untouched.rs` in the working tree so disk != `feature`.
    git(root, &["checkout", "main"]);
    std::fs::write(root.join("untouched.rs"), "pub fn wiped() -> usize { 0 }\n")
        .expect("overwrite untouched.rs in working tree");

    let registry = support::pack_registry(&["rust"]).expect("rust pack");
    let root_utf8 = Utf8PathBuf::from_path_buf(root.to_path_buf()).expect("utf8 path");
    let options = WalkOptions::new(HashSet::new()).with_duplication(DuplicationConfig::new(25, 4));

    let report =
        analyze_diff(&[root_utf8], "main..feature", &registry, &options).expect("commit diff");
    assert_eq!(
        report.duplicates().len(),
        1,
        "should detect duplicate against untouched.rs blob at `feature`"
    );
    let files: Vec<&str> = report.duplicates()[0]
        .occurrences()
        .iter()
        .map(|occ| occ.file().as_str())
        .collect();
    assert!(
        files.contains(&"target.rs"),
        "expected target.rs in {files:?}"
    );
    assert!(
        files.contains(&"untouched.rs"),
        "expected untouched.rs in {files:?}"
    );
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn render_json(report: &DiffReport) -> serde_json::Value {
    let mut out = Vec::new();
    render::diff(
        report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
        &mut out,
    )
    .expect("render diff json");
    serde_json::from_slice(&out).expect("valid json")
}

/// A repo whose only commit has Rust, Python, TypeScript, and Go files. The working tree changes
/// `lib.rs` and `script.py`, deletes `old.py`, adds an untracked `app.ts`, and leaves `main.go`
/// alone.
#[expect(clippy::expect_used, reason = "Integration test helper")]
fn init_mixed_language_repo() -> tempfile::TempDir {
    let dir = init_git_repo();
    let root = dir.path();
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("write file");

    write("lib.rs", "pub fn value() -> i32 { 1 }\n");
    write("script.py", "def run():\n    return 1\n");
    write("old.py", "def old():\n    return 1\n");
    write("main.go", "package main\n\nfunc main() {}\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    write(
        "lib.rs",
        "pub fn value(a: bool) -> i32 { if a { 1 } else { 2 } }\n",
    );
    write("script.py", "def run():\n    return 2\n");
    write("app.ts", "export function app() { return null; }\n");
    write("notes.md", "# notes\n");
    std::fs::remove_file(root.join("old.py")).expect("remove old.py");
    dir
}

#[test]
fn diff_without_packs_names_the_packs_its_changed_files_need() {
    let dir = init_mixed_language_repo();
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let options = WalkOptions::new(HashSet::new());

    let report = analyze_diff(&[root], "HEAD", &LanguageRegistry::new(), &options)
        .expect("diff should work");

    // `main.go` did not change, so the comparison would not have covered it.
    assert_eq!(
        render_text(&report),
        "\
No language packs installed for changed files:
  python      2 files  (.py)
  rust        1 file   (.rs)
  typescript  1 file   (.ts)

Install with:
  bp lang add python rust typescript
"
    );
    let json = render_json(&report);
    assert_eq!(json["schema_version"], 1);
    assert_eq!(
        json["uninstalled_packs"],
        serde_json::json!([
            { "pack": "python", "display": "Python", "files": 2, "extensions": ["py"] },
            { "pack": "rust", "display": "Rust", "files": 1, "extensions": ["rs"] },
            { "pack": "typescript", "display": "TypeScript", "files": 1, "extensions": ["ts"] },
        ])
    );
}

#[test]
fn diff_with_some_packs_adds_a_skipped_line() {
    let dir = init_mixed_language_repo();
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let registry = support::pack_registry(&["rust"]).expect("rust pack");
    let options = WalkOptions::new(HashSet::new());
    let hint = "Skipped 2 Python, 1 TypeScript files (no pack installed — run: bp lang add python typescript)\n";

    let report = analyze_diff(std::slice::from_ref(&root), "HEAD", &registry, &options)
        .expect("diff should work");
    let text = render_text(&report);
    assert!(
        text.starts_with("Diff vs HEAD (1 files, 1 functions)\n"),
        "{text}"
    );
    assert!(text.ends_with(&format!("\n\n{hint}")), "{text}");
    let json = render_json(&report);
    assert_eq!(json["functions"][0]["name"], "value");
    assert_eq!(json["uninstalled_packs"][0]["pack"], "python");
    assert_eq!(json["uninstalled_packs"][1]["pack"], "typescript");

    // A compared file with no metric changes still makes "no changes" true for that file.
    std::fs::write(
        root.join("lib.rs"),
        "// comment\npub fn value() -> i32 { 1 }\n",
    )
    .expect("write lib.rs");
    let report = analyze_diff(std::slice::from_ref(&root), "HEAD", &registry, &options)
        .expect("diff should work");
    assert_eq!(
        render_text(&report),
        format!("Diff vs HEAD: no complexity or duplication changes.\n{hint}")
    );
}

#[test]
fn diff_counts_only_skipped_files_its_filters_would_have_compared() {
    let dir = init_mixed_language_repo();
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let registry = support::pack_registry(&["rust"]).expect("rust pack");
    let rust = registry
        .resolve_cli_name("rust")
        .expect("rust language")
        .slug()
        .clone();
    let all = WalkOptions::new(HashSet::new());

    let cases = [
        ("path", root.join("lib.rs"), all.clone()),
        (
            "glob",
            root.clone(),
            all.with_globs(vec!["!*.py".to_owned(), "!*.ts".to_owned()]),
        ),
        ("lang", root, WalkOptions::new(HashSet::from([rust]))),
    ];
    for (name, path, options) in cases {
        let report = analyze_diff(&[path], "HEAD", &registry, &options).expect("diff should work");
        assert_eq!(report.files_compared(), 1, "{name}");
        assert!(report.uninstalled_packs().is_empty(), "{name}");
        assert!(!render_text(&report).contains("bp lang add"), "{name}");
        assert!(
            render_json(&report).get("uninstalled_packs").is_none(),
            "{name}"
        );
    }
}
