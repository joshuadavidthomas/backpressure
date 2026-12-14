use std::collections::HashSet;
use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

use backpressure::cli::Cli;
use backpressure::cli::Command as BpCommand;
use backpressure::config::load_config;
use backpressure::diff::analyze_diff;
use backpressure::dupes::DuplicateCluster;
use backpressure::dupes::DuplicateSort;
use backpressure::dupes::DuplicationConfig;
use backpressure::dupes::DuplicationMode;
use backpressure::dupes::TokenNormalization;
use backpressure::error::Error;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::metrics::MetricKind;
use backpressure::metrics::RepoReport;
use backpressure::metrics::TokenExtraction;
use backpressure::metrics::analyze_bytes_with_tokens;
use backpressure::metrics::analyze_source;
use backpressure::query::QueryIndex;
use backpressure::report::ColorPreference;
use backpressure::report::DuplicateLayout;
use backpressure::report::OutputFormat;
use backpressure::report::RenderOptions;
use backpressure::report::SnippetMode;
use backpressure::report::ViewMode;
use backpressure::report::render;
use backpressure::report::render_diff;
use backpressure::walk::WalkOptions;
use backpressure::walk::analyze_paths;
use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::Parser;

#[path = "support/registry.rs"]
mod support;

static REGISTRY: LazyLock<Result<LanguageRegistry, Error>> =
    LazyLock::new(|| support::pack_registry(&["python", "rust"]));

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn registry() -> &'static LanguageRegistry {
    REGISTRY
        .as_ref()
        .expect("python and rust packs should install and load")
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(args)
        .status()
        .expect("git should execute");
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

#[expect(clippy::expect_used, reason = "Integration test fixture helper")]
fn write_propmix_fixture_tree(root: &Utf8Path) {
    let setup = r"    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)

    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):";

    // Site 2 varies indentation, injects a comment, and wraps arguments onto one line.
    std::fs::write(
        root.join("workspace.py"),
        format!(
            "def load_workspace(request):\n{setup}\n        return fetch_workspace_rows(request)\n\n\
             def save_workspace(request, payload):\n    if payload:\n        # Comment inside duplicated block should be ignored.\n\
                     user_profile = getattr(request.user, 'profile', None)\n        client_id = getattr(user_profile, 'client_id', None)\n\
                     with propmix_call_context(\n\
                         source=PropMixCallSource.INTERACTIVE, client_id=str(client_id) if client_id else None,\n\
                     ):\n\
                         persist_workspace(payload)\n"
        ),
    )
    .expect("write workspace.py");

    std::fs::write(
        root.join("data.py"),
        format!("def load_data(request):\n{setup}\n        return query_primary_data()\n"),
    )
    .expect("write data.py");

    std::fs::write(
        root.join("api_data.py"),
        format!("def api_fetch(request):\n{setup}\n        return serialize_api_data()\n"),
    )
    .expect("write api_data.py");

    std::fs::write(
        root.join("session.py"),
        format!(
            "def open_session(request):\n{setup}\n        return create_session()\n\n\
             def close_session(request):\n{setup}\n        return finalize_session()\n"
        ),
    )
    .expect("write session.py");
}

#[test]
fn detects_repeated_context_manager_setup_across_files_ignoring_comments_and_wrapping() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    write_propmix_fixture_tree(&root);

    let options = WalkOptions::new(HashSet::new());
    let report = analyze_paths(&[root], registry(), &options).expect("analyze");
    let dup = report.duplication();

    assert_eq!(dup.clusters_count(), 1);
    let cluster = &dup.clusters()[0];
    assert_eq!(cluster.language(), "python");
    assert_eq!(cluster.occurrences().len(), 6);
    assert!(cluster.tokens() >= 45);
    assert!(dup.duplicated_lines() > 0);
    assert!(dup.duplicated_lines() <= report.lines());

    let mut text = Vec::new();
    render(
        &report,
        RenderOptions::new(
            ViewMode::Duplicates,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_color(ColorPreference::Never),
        &mut text,
    )
    .expect("render duplicates text");
    let text = String::from_utf8(text).expect("utf8");
    assert!(text.contains("6x"));
    assert!(text.contains("workspace.py:"));
    assert!(text.contains("session.py:"));

    let mut json_buf = Vec::new();
    render(
        &report,
        RenderOptions::new(
            ViewMode::Duplicates,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
        &mut json_buf,
    )
    .expect("render duplicates json");
    let json: serde_json::Value = serde_json::from_slice(&json_buf).expect("valid json");
    assert_eq!(json["overview"]["duplication"]["clusters"], 1);
    assert_eq!(
        json["duplicates"][0]["occurrences"]
            .as_array()
            .map(Vec::len),
        Some(6)
    );
}

#[test]
fn diff_reports_only_introduced_or_expanded_duplicates_and_ignores_untouched_ones() {
    let dir = init_git_repo();
    let root = dir.path();

    let preexisting_block = r"def existing_one(request):
    account = getattr(request, 'account', None)
    tenant = getattr(account, 'tenant_id', None)
    with audit_scope(
        mode=AuditMode.BACKGROUND,
        tenant_id=str(tenant) if tenant else None,
    ):
        return run_job_one()


def existing_two(request):
    account = getattr(request, 'account', None)
    tenant = getattr(account, 'tenant_id', None)
    with audit_scope(
        mode=AuditMode.BACKGROUND,
        tenant_id=str(tenant) if tenant else None,
    ):
        return run_job_two()
";

    std::fs::write(root.join("views.py"), preexisting_block).expect("write initial views.py");
    git(root, &["add", "views.py"]);
    git(root, &["commit", "-m", "initial"]);

    // Modify views.py by adding an unrelated function AND editing only a comment inside existing_one.
    // Neither change introduces or expands duplication.
    let updated_clean = format!(
        "{}\n\ndef unrelated(x):\n    return x + 1\n",
        preexisting_block.replace(
            "mode=AuditMode.BACKGROUND,",
            "# comment tweak only\n        mode=AuditMode.BACKGROUND,",
        )
    );
    std::fs::write(root.join("views.py"), &updated_clean).expect("write clean edit");

    let root_utf8 = Utf8PathBuf::from_path_buf(root.to_path_buf()).expect("utf8");
    let options = WalkOptions::new(HashSet::new());
    let clean_diff = analyze_diff(
        std::slice::from_ref(&root_utf8),
        "HEAD",
        registry(),
        &options,
    )
    .expect("clean diff");
    assert!(
        clean_diff.duplicates().is_empty(),
        "pre-existing untouched or comment-edited clone must not be flagged: {:?}",
        clean_diff.duplicates()
    );

    // Now introduce a brand-new repeated block across views.py and an untracked new_views.py.
    let new_block = r"    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)

    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):";

    std::fs::write(
        root.join("views.py"),
        format!("{updated_clean}\ndef view_a(request):\n{new_block}\n        return 1\n"),
    )
    .expect("append view_a");
    std::fs::write(
        root.join("new_views.py"),
        format!(
            "def view_b(request):\n{new_block}\n        return 2\n\n\ndef view_c(request):\n{new_block}\n        return 3\n"
        ),
    )
    .expect("write new_views.py");

    let dup_diff = analyze_diff(
        std::slice::from_ref(&root_utf8),
        "HEAD",
        registry(),
        &options,
    )
    .expect("dup diff");
    assert_eq!(dup_diff.duplicates().len(), 1);
    assert_eq!(dup_diff.duplicates()[0].occurrences().len(), 3);

    let mut out = Vec::new();
    render_diff(
        &dup_diff,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_color(ColorPreference::Never),
        &mut out,
    )
    .expect("render diff");
    let rendered = String::from_utf8(out).expect("utf8");
    assert!(rendered.contains("Duplicates introduced"));
    assert!(rendered.contains("3x"));
    assert!(rendered.contains("views.py:"));
    assert!(rendered.contains("new_views.py:"));
}

#[test]
fn config_duplicates_table_controls_thresholds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");

    let sample = r"def a(request):
    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)
    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):
        return 1

def b(request):
    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)
    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):
        return 2
";
    std::fs::write(root.join("app.py"), sample).expect("write app.py");
    std::fs::write(
        root.join(".bp.toml"),
        "[duplicates]\nmin_tokens = 100\nmin_lines = 4\n",
    )
    .expect("write .bp.toml");

    let config = load_config(&root, None).expect("load config");
    assert_eq!(config.duplication().min_tokens(), 100);
    assert_eq!(config.duplication().min_lines(), 4);

    let strict_opts = WalkOptions::new(HashSet::new()).with_duplication(config.duplication());
    let strict_report = analyze_paths(std::slice::from_ref(&root), registry(), &strict_opts)
        .expect("strict analyze");
    assert_eq!(strict_report.duplication().clusters_count(), 0);

    let loose_opts =
        WalkOptions::new(HashSet::new()).with_duplication(DuplicationConfig::new(20, 3));
    let loose_report = analyze_paths(&[root], registry(), &loose_opts).expect("loose analyze");
    assert_eq!(loose_report.duplication().clusters_count(), 1);
}

#[test]
fn covered_file_still_partners_with_new_third_file_duplicate() {
    let spec = registry().get(&LanguageSlug::new("rust")).expect("rust");

    // File A and File B share a large 2-function block that covers 100% of File A.
    // File C duplicates only the second function from File A.
    let fn_one = r"fn part_one(items: &[i32]) -> i32 {
    let mut total = 0;
    for &item in items {
        if item > 0 {
            total += item * 2;
        }
    }
    total
}
";
    let fn_two = r"fn part_two(values: &[i32]) -> i32 {
    let mut acc = 1;
    for &val in values {
        if val > 1 {
            acc = acc.saturating_add(val * 3);
        }
    }
    acc
}
";

    let file_a =
        analyze_source(Utf8Path::new("a.rs"), spec, &format!("{fn_one}\n{fn_two}")).expect("a.rs");
    let file_b = analyze_source(
        Utf8Path::new("b.rs"),
        spec,
        &format!("{fn_one}\n{fn_two}\nfn extra() -> i32 {{ 42 }}\n"),
    )
    .expect("b.rs");
    let file_c = analyze_source(Utf8Path::new("c.rs"), spec, fn_two).expect("c.rs");

    let report = RepoReport::from_files_with_duplication(
        vec![file_a, file_b, file_c],
        DuplicationConfig::new(25, 4),
    );

    let mentions_c = report
        .duplication()
        .clusters()
        .iter()
        .any(|c| c.occurrences().iter().any(|o| o.file() == "c.rs"));
    assert!(
        mentions_c,
        "c.rs should still match its shared block in a.rs/b.rs: {:?}",
        report.duplication().clusters()
    );
}

#[test]
fn periodic_repetitive_file_handles_non_overlapping_spans_cleanly() {
    let spec = registry().get(&LanguageSlug::new("rust")).expect("rust");
    let mut source = String::from("fn many() {\n");
    for _ in 0..200 {
        source.push_str("    let x = compute_value(1, 2, 3);\n");
    }
    source.push_str("}\n");

    let file = analyze_source(Utf8Path::new("repeat.rs"), spec, &source).expect("parse");
    let report = RepoReport::from_files(vec![file]);
    let dup = report.duplication();

    assert!(dup.clusters_count() >= 1);
    assert!(dup.duplicated_lines() <= report.lines());
    assert!(dup.duplication_pct() <= 100.0);

    for cluster in dup.clusters() {
        assert!(cluster.occurrences().len() >= 2);
        for pair in cluster.occurrences().windows(2) {
            if pair[0].file() == pair[1].file() {
                assert!(pair[0].end_line() <= pair[1].start_line());
            }
        }
    }
}

#[test]
fn without_duplication_skips_token_extraction_and_clustering() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    write_propmix_fixture_tree(&root);

    let options = WalkOptions::new(HashSet::new()).without_duplication();
    let report = analyze_paths(&[root], registry(), &options).expect("analyze");

    assert_eq!(report.files(), 4);
    assert_eq!(report.functions(), 6);
    assert_eq!(report.duplication().clusters_count(), 0);
    assert!(
        report
            .file_metrics()
            .iter()
            .all(|file| file.tokens().is_empty())
    );
}

#[test]
fn diff_catches_duplicating_block_from_untouched_repo_file_and_respects_excludes() {
    let dir = init_git_repo();
    let root = dir.path();

    let shared_block = r"    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)

    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):";

    std::fs::create_dir_all(root.join("vendor")).expect("mkdir vendor");
    std::fs::write(
        root.join("untouched.py"),
        format!("def existing_view(request):\n{shared_block}\n        return load_existing()\n"),
    )
    .expect("write untouched.py");
    std::fs::write(
        root.join("vendor/excluded.py"),
        format!("def vendor_view(request):\n{shared_block}\n        return load_vendor()\n"),
    )
    .expect("write vendor/excluded.py");
    std::fs::write(root.join(".bp.toml"), "exclude = [\"vendor/\"]\n").expect("write .bp.toml");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    // Add a single new file pasting the same block that already exists in untouched.py.
    std::fs::write(
        root.join("new_endpoint.py"),
        format!("def new_view(request):\n{shared_block}\n        return load_new()\n"),
    )
    .expect("write new_endpoint.py");

    let root_utf8 = Utf8PathBuf::from_path_buf(root.to_path_buf()).expect("utf8");
    let config = load_config(&root_utf8, None).expect("load config");
    let options = WalkOptions::new(HashSet::new()).with_excludes(config.excludes().to_vec());

    let diff = analyze_diff(
        std::slice::from_ref(&root_utf8),
        "HEAD",
        registry(),
        &options,
    )
    .expect("diff against untouched");
    assert_eq!(diff.duplicates().len(), 1);
    let cluster = &diff.duplicates()[0];
    let files: Vec<&str> = cluster
        .occurrences()
        .iter()
        .map(|occ| occ.file().as_str())
        .collect();
    assert_eq!(files, ["new_endpoint.py", "untouched.py"]);
}

#[test]
fn diff_ignores_moving_duplicate_out_of_deleted_file_and_catches_expanding_untouched_clone() {
    let dir = init_git_repo();
    let root = dir.path();

    let shared_block = r"    account = getattr(request, 'account', None)
    tenant = getattr(account, 'tenant_id', None)
    with audit_scope(
        mode=AuditMode.BACKGROUND,
        tenant_id=str(tenant) if tenant else None,
    ):";

    std::fs::write(
        root.join("untouched.py"),
        format!(
            "def first(request):\n{shared_block}\n        return 1\n\n\
             def second(request):\n{shared_block}\n        return 2\n"
        ),
    )
    .expect("write untouched.py");
    std::fs::write(
        root.join("old_caller.py"),
        format!("def moved(request):\n{shared_block}\n        return 3\n"),
    )
    .expect("write old_caller.py");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    // Move old_caller.py -> new_caller.py (copy count stays 3 -> 3, no net duplication introduced).
    std::fs::remove_file(root.join("old_caller.py")).expect("remove old_caller.py");
    std::fs::write(
        root.join("new_caller.py"),
        format!("def moved(request):\n{shared_block}\n        return 3\n"),
    )
    .expect("write new_caller.py");

    let root_utf8 = Utf8PathBuf::from_path_buf(root.to_path_buf()).expect("utf8");
    let options = WalkOptions::new(HashSet::new());
    let move_diff = analyze_diff(
        std::slice::from_ref(&root_utf8),
        "HEAD",
        registry(),
        &options,
    )
    .expect("move diff");
    assert!(
        move_diff.duplicates().is_empty(),
        "moving a copy out of a deleted file should not report new duplication: {:?}",
        move_diff.duplicates()
    );

    // Now add a 4th copy in new_caller.py -> count expands 3 -> 4 and must be reported.
    std::fs::write(
        root.join("new_caller.py"),
        format!(
            "def moved(request):\n{shared_block}\n        return 3\n\n\
             def fourth(request):\n{shared_block}\n        return 4\n"
        ),
    )
    .expect("append fourth");

    let expanded_diff =
        analyze_diff(&[root_utf8], "HEAD", registry(), &options).expect("expanded diff");
    assert_eq!(expanded_diff.duplicates().len(), 1);
    assert_eq!(expanded_diff.duplicates()[0].occurrences().len(), 4);
}

#[test]
fn shifted_slice_caps_already_covered_partners() {
    let spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");

    // 6 sites share a long 7-line TableStyle block (higher impact, so accepted first).
    // 2 additional sites share only the last 4 lines (shifted suffix).
    // The secondary shifted cluster must not echo all 6 already-covered sites; it keeps only the
    // 2 fresh sites plus 1 canonical covered partner (3x instead of 8x).
    let mut full_sites = String::new();
    for idx in 0..6 {
        writeln!(
            full_sites,
            "def full_{idx}(table_{idx}):\n\
             \x20   table_{idx}.setStyle(TableStyle([\n\
             \x20       ('FONTNAME', (0, 0), (-1, -1), 'Helvetica'),\n\
             \x20       ('FONTSIZE', (0, 0), (-1, -1), 9),\n\
             \x20       ('LEFTPADDING', (0, 0), (-1, -1), 0),\n\
             \x20       ('RIGHTPADDING', (0, 0), (-1, -1), 0),\n\
             \x20       ('TOPPADDING', (0, 0), (-1, -1), 0),\n\
             \x20       ('BOTTOMPADDING', (0, 0), (-1, -1), 0),\n\
             \x20       ('VALIGN', (0, 0), (-1, -1), 'TOP'),\n\
             \x20   ]))\n\
             \x20   return {idx}\n"
        )
        .expect("write to String");
    }

    let shifted_sites = "\
def shifted_a(other_a):
    other_a.setStyle(TableStyle([
        ('RIGHTPADDING', (0, 0), (-1, -1), 0),
        ('TOPPADDING', (0, 0), (-1, -1), 0),
        ('BOTTOMPADDING', (0, 0), (-1, -1), 0),
        ('VALIGN', (0, 0), (-1, -1), 'TOP'),
    ]))
    return 100

def shifted_b(other_b):
    other_b.setStyle(TableStyle([
        ('RIGHTPADDING', (0, 0), (-1, -1), 0),
        ('TOPPADDING', (0, 0), (-1, -1), 0),
        ('BOTTOMPADDING', (0, 0), (-1, -1), 0),
        ('VALIGN', (0, 0), (-1, -1), 'TOP'),
    ]))
    return 200
";

    let file_full = analyze_source(Utf8Path::new("full.py"), spec, &full_sites).expect("full.py");
    let file_shifted =
        analyze_source(Utf8Path::new("shifted.py"), spec, shifted_sites).expect("shifted.py");

    let report = RepoReport::from_files_with_duplication(
        vec![file_full, file_shifted],
        DuplicationConfig::new(35, 4),
    );
    let clusters = report.duplication().clusters();
    assert_eq!(
        clusters.len(),
        2,
        "expected primary full cluster + 1 capped shifted cluster: {clusters:#?}"
    );
    assert_eq!(clusters[0].occurrences().len(), 6);
    assert_eq!(
        clusters[1].occurrences().len(),
        3,
        "shifted cluster should include 2 fresh sites + 1 canonical partner, not all 6 covered sites: {:#?}",
        clusters[1]
    );
    assert_eq!(
        clusters[1]
            .occurrences()
            .iter()
            .filter(|occ| occ.file() == "shifted.py")
            .count(),
        2
    );
    assert_eq!(
        clusters[1]
            .occurrences()
            .iter()
            .filter(|occ| occ.file() == "full.py")
            .count(),
        1
    );
}

#[test]
fn one_line_fringe_over_covered_block_is_suppressed() {
    let spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");

    // 6 sites have 5 lines (`LEFT..VALIGN`), 2 sites have 4 lines (`RIGHT..VALIGN`).
    // Because the 8x 4-line block has higher impact, it is accepted first and covers all 8 sites;
    // the 6x 5-line block only adds a 1-line fringe (< 50% uncovered) and must not re-emit a
    // second overlapping cluster.
    let mut full_sites = String::new();
    for idx in 0..6 {
        writeln!(
            full_sites,
            "def full_{idx}(table_{idx}):\n\
             \x20   table_{idx}.setStyle(TableStyle([\n\
             \x20       ('LEFTPADDING', (0, 0), (-1, -1), 0),\n\
             \x20       ('RIGHTPADDING', (0, 0), (-1, -1), 0),\n\
             \x20       ('TOPPADDING', (0, 0), (-1, -1), 0),\n\
             \x20       ('BOTTOMPADDING', (0, 0), (-1, -1), 0),\n\
             \x20       ('VALIGN', (0, 0), (-1, -1), 'TOP'),\n\
             \x20   ]))\n\
             \x20   return {idx}\n"
        )
        .expect("write to String");
    }
    let shifted_sites = "\
def shifted_a(other_a):
    other_a.setStyle(TableStyle([
        ('RIGHTPADDING', (0, 0), (-1, -1), 0),
        ('TOPPADDING', (0, 0), (-1, -1), 0),
        ('BOTTOMPADDING', (0, 0), (-1, -1), 0),
        ('VALIGN', (0, 0), (-1, -1), 'TOP'),
    ]))
    return 100

def shifted_b(other_b):
    other_b.setStyle(TableStyle([
        ('RIGHTPADDING', (0, 0), (-1, -1), 0),
        ('TOPPADDING', (0, 0), (-1, -1), 0),
        ('BOTTOMPADDING', (0, 0), (-1, -1), 0),
        ('VALIGN', (0, 0), (-1, -1), 'TOP'),
    ]))
    return 200
";

    let file_full = analyze_source(Utf8Path::new("full.py"), spec, &full_sites).expect("full.py");
    let file_shifted =
        analyze_source(Utf8Path::new("shifted.py"), spec, shifted_sites).expect("shifted.py");

    let report = RepoReport::from_files_with_duplication(
        vec![file_full, file_shifted],
        DuplicationConfig::new(35, 4),
    );
    assert_eq!(
        report.duplication().clusters().len(),
        1,
        "1-line fringe over an already-covered block should not emit a second overlapping cluster: {:#?}",
        report.duplication().clusters()
    );
    assert_eq!(report.duplication().clusters()[0].occurrences().len(), 8);
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn render_to_string(report: &RepoReport, options: RenderOptions) -> String {
    let mut buf = Vec::new();
    render(report, options, &mut buf).expect("render should succeed");
    String::from_utf8(buf).expect("valid utf8")
}

#[test]
fn enclosing_function_attribution_picks_innermost_and_omits_module_level() {
    let spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");

    let shared_body = "\
    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)
    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):
        dispatch_payload(client_id)";

    let nested_source = format!(
        "def outer_handler(request):\n\
         \x20   def inner_helper(request):\n\
         {}\n\
         \x20   return inner_helper(request)\n\n\
         def direct_post(request):\n\
         {shared_body}\n",
        shared_body
            .lines()
            .map(|line| format!("    {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    );

    let module_source = "\
CONFIG_A = build_registry(
    source=PropMixCallSource.INTERACTIVE,
    timeout=30,
    retries=3,
    backoff=1.5,
    strict=True,
)

CONFIG_B = build_registry(
    source=PropMixCallSource.INTERACTIVE,
    timeout=30,
    retries=3,
    backoff=1.5,
    strict=True,
)
";

    let fn_file = analyze_source(Utf8Path::new("views.py"), spec, &nested_source).expect("views");
    let mod_file =
        analyze_source(Utf8Path::new("settings.py"), spec, module_source).expect("settings");
    let report = RepoReport::from_files_with_duplication(
        vec![fn_file, mod_file],
        DuplicationConfig::new(25, 4),
    );

    let fn_cluster = report
        .duplication()
        .clusters()
        .iter()
        .find(|c| c.occurrences().iter().all(|o| o.file() == "views.py"))
        .expect("views.py cluster");
    let attributed: Vec<Option<&str>> = fn_cluster
        .occurrences()
        .iter()
        .map(|o| o.function())
        .collect();
    assert_eq!(attributed, vec![Some("inner_helper"), Some("direct_post")]);

    let mod_cluster = report
        .duplication()
        .clusters()
        .iter()
        .find(|c| c.occurrences().iter().all(|o| o.file() == "settings.py"))
        .expect("settings.py cluster");
    assert!(
        mod_cluster
            .occurrences()
            .iter()
            .all(|o| o.function().is_none())
    );

    let dupes_opts =
        |fmt| RenderOptions::new(ViewMode::Duplicates, fmt, MetricKind::Cognitive, None);
    let text = render_to_string(&report, dupes_opts(OutputFormat::Text));
    assert!(text.contains("  (inner_helper)"));
    assert!(text.contains("  (direct_post)"));
    for line in text.lines().filter(|l| l.contains("settings.py:")) {
        assert!(!line.contains('('), "module-level line had parens: {line}");
    }

    let json: serde_json::Value =
        serde_json::from_str(&render_to_string(&report, dupes_opts(OutputFormat::Json)))
            .expect("valid json");
    let clusters_json = json["duplicates"].as_array().expect("duplicates array");
    let mod_json = clusters_json
        .iter()
        .find(|c| c["occurrences"][0]["file"] == "settings.py")
        .expect("settings cluster json");
    assert!(mod_json["occurrences"][0].get("function").is_none());
    let fn_json = clusters_json
        .iter()
        .find(|c| c["occurrences"][0]["file"] == "views.py")
        .expect("views cluster json");
    assert_eq!(fn_json["occurrences"][0]["function"], "inner_helper");
    assert_eq!(fn_json["occurrences"][1]["function"], "direct_post");
}

#[test]
fn snippet_preview_caps_long_blocks_at_three_lines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    write_propmix_fixture_tree(&root);

    let report =
        analyze_paths(&[root], registry(), &WalkOptions::new(HashSet::new())).expect("analyze");

    let base_opts = RenderOptions::new(
        ViewMode::Duplicates,
        OutputFormat::Text,
        MetricKind::Cognitive,
        None,
    );
    let hidden = render_to_string(&report, base_opts.with_snippet(SnippetMode::Hidden));
    assert!(!hidden.contains("      | "));

    let preview = render_to_string(&report, base_opts.with_snippet(SnippetMode::Preview));
    let snippet_lines: Vec<&str> = preview
        .lines()
        .filter(|line| line.starts_with("      | "))
        .collect();
    assert_eq!(
        snippet_lines,
        vec![
            "      | user_profile = getattr(request.user, 'profile', None)",
            "      | client_id = getattr(user_profile, 'client_id', None)",
            "      | with propmix_call_context(",
            "      | ...",
        ]
    );
}

#[test]
fn snippet_preview_omits_ellipsis_for_short_blocks_and_skips_missing_files() {
    let short_dir = tempfile::tempdir().expect("short tempdir");
    let short_root = Utf8PathBuf::from_path_buf(short_dir.path().to_path_buf()).expect("utf8");
    let short_src = "\
def one(req, cfg):
    tag_one = 101
    alpha = compute_primary(req.user, cfg.env, cfg.region, cfg.timeout)

    beta = compute_secondary(alpha, req.headers, cfg.retries, cfg.strict)
    gamma = finalize_response(alpha, beta, req.trace_id)
    yield gamma

def two(req, cfg):
    tag_two = 202
    alpha = compute_primary(req.user, cfg.env, cfg.region, cfg.timeout)

    beta = compute_secondary(alpha, req.headers, cfg.retries, cfg.strict)
    gamma = finalize_response(alpha, beta, req.trace_id)
    return gamma
";
    std::fs::write(short_root.join("short.py"), short_src).expect("write short.py");
    let short_report = analyze_paths(
        &[short_root],
        registry(),
        &WalkOptions::new(HashSet::new()).with_duplication(DuplicationConfig::new(25, 4)),
    )
    .expect("analyze short");

    let preview_opts = RenderOptions::new(
        ViewMode::Duplicates,
        OutputFormat::Text,
        MetricKind::Cognitive,
        None,
    )
    .with_snippet(SnippetMode::Preview);
    let short_text = render_to_string(&short_report, preview_opts);
    let short_snippet_lines: Vec<&str> = short_text
        .lines()
        .filter(|line| line.starts_with("      | "))
        .collect();
    assert_eq!(short_snippet_lines.len(), 3);
    assert!(!short_text.contains("| ..."));

    // In-memory report whose paths do not exist on disk must gracefully skip snippets.
    let spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");
    let mem_file =
        analyze_source(Utf8Path::new("nonexistent/virtual.py"), spec, short_src).expect("parse");
    let mem_report =
        RepoReport::from_files_with_duplication(vec![mem_file], DuplicationConfig::new(25, 4));
    let mem_text = render_to_string(&mem_report, preview_opts);
    assert!(mem_text.contains("nonexistent/virtual.py:"));
    assert!(!mem_text.contains("      | "));
}

#[test]
fn diff_attaches_functions_for_untouched_files_and_renders_snippets() {
    let dir = init_git_repo();
    let root = dir.path();

    let shared_block = r"    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)
    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):";

    std::fs::write(
        root.join("untouched.py"),
        format!(
            "def existing_view(request, existing_flag):\n    kind = 101\n{shared_block}\n        yield load_existing(existing_flag)\n"
        ),
    )
    .expect("write untouched.py");
    git(root, &["add", "untouched.py"]);
    git(root, &["commit", "-m", "initial"]);

    std::fs::write(
        root.join("added.py"),
        format!(
            "def added_view(request, added_flag):\n    kind = 202\n{shared_block}\n        return load_added(added_flag)\n"
        ),
    )
    .expect("write added.py");

    let root_utf8 = Utf8PathBuf::from_path_buf(root.to_path_buf()).expect("utf8");
    let diff = analyze_diff(
        &[root_utf8],
        "HEAD",
        registry(),
        &WalkOptions::new(HashSet::new()),
    )
    .expect("diff");
    assert_eq!(diff.duplicates().len(), 1);
    let funcs: Vec<Option<&str>> = diff.duplicates()[0]
        .occurrences()
        .iter()
        .map(|o| o.function())
        .collect();
    assert_eq!(funcs, vec![Some("added_view"), Some("existing_view")]);

    let mut out = Vec::new();
    render_diff(
        &diff,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_snippet(SnippetMode::Preview),
        &mut out,
    )
    .expect("render diff preview");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("      | user_profile = getattr(request.user, 'profile', None)"));
    assert!(text.contains("      | ..."));
    assert!(text.contains("added.py:3-8  (added_view)"));
    assert!(text.contains("untouched.py:3-8  (existing_view)"));
}

#[test]
fn duplicate_sort_orders_by_impact_tokens_lines_and_count() {
    let spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");

    // Four distinct clusters with different winners across all four sort modes:
    // - tokens_win:  2x, ~74 tokens,  5 lines  (highest `tokens`)
    // - impact_win:  4x, ~48 tokens,  6 lines  (highest `impact`)
    // - lines_win:   2x, ~40 tokens, 12 lines  (highest `lines`)
    // - count_win:   5x, ~30 tokens,  4 lines  (highest `count`)
    let tokens_block = "\
    tok_a = call_alpha(p1, p2, p3, p4, p5, p6, p7, p8)
    tok_b = call_beta(tok_a, q1, q2, q3, q4, q5, q6, q7)
    tok_c = call_gamma(tok_a, tok_b, r1, r2, r3, r4, r5)
    tok_d = call_delta(tok_b, tok_c, s1, s2, s3, s4)
    return combine_tokens_winner(tok_a, tok_b, tok_c, tok_d)";

    let impact_block = "\
    imp_a = load_impact_one(x1, x2, x3, x4)
    imp_b = load_impact_two(imp_a, y1, y2, y3)
    imp_c = load_impact_three(imp_b, z1, z2)
    imp_d = load_impact_four(imp_c, w1, w2)
    imp_e = load_impact_five(imp_d, v1, v2)
    return finalize_impact_winner(imp_e, imp_a)";

    let lines_block = "\
    ln_01 = step_one(a)
    ln_02 = step_two(ln_01)
    ln_03 = step_three(ln_02)
    ln_04 = step_four(ln_03)
    ln_05 = step_five(ln_04)
    ln_06 = step_six(ln_05)
    ln_07 = step_seven(ln_06)
    ln_08 = step_eight(ln_07)
    ln_09 = step_nine(ln_08)
    ln_10 = step_ten(ln_09)
    ln_11 = step_eleven(ln_10)
    return step_twelve(ln_11)";

    let count_block = "\
    cnt_a = fetch_count_one(u1, u2, u3)
    cnt_b = fetch_count_two(cnt_a, u4, u5)
    cnt_c = fetch_count_three(cnt_b, u6)
    return finalize_count_winner(cnt_c)";

    let mut tokens_src = String::new();
    for i in 0..2 {
        writeln!(tokens_src, "def tok_fn_{i}():\n{tokens_block}\n").expect("write");
    }
    let mut impact_src = String::new();
    for i in 0..4 {
        writeln!(impact_src, "def imp_fn_{i}():\n{impact_block}\n").expect("write");
    }
    let mut lines_src = String::new();
    for i in 0..2 {
        writeln!(lines_src, "def line_fn_{i}():\n{lines_block}\n").expect("write");
    }
    let mut count_src = String::new();
    for i in 0..5 {
        writeln!(count_src, "def cnt_fn_{i}():\n{count_block}\n").expect("write");
    }

    let report = RepoReport::from_files_with_duplication(
        vec![
            analyze_source(Utf8Path::new("tokens.py"), spec, &tokens_src).expect("tokens"),
            analyze_source(Utf8Path::new("impact.py"), spec, &impact_src).expect("impact"),
            analyze_source(Utf8Path::new("lines.py"), spec, &lines_src).expect("lines"),
            analyze_source(Utf8Path::new("count.py"), spec, &count_src).expect("count"),
        ],
        DuplicationConfig::new(20, 4),
    );
    assert_eq!(report.duplication().clusters_count(), 4);

    let first_file_for = |sort: DuplicateSort| -> String {
        let json_raw = render_to_string(
            &report,
            RenderOptions::new(
                ViewMode::Duplicates,
                OutputFormat::Json,
                MetricKind::Cognitive,
                Some(1),
            )
            .with_duplicate_sort(sort),
        );
        let json: serde_json::Value = serde_json::from_str(&json_raw).expect("valid json");
        json["duplicates"][0]["occurrences"][0]["file"]
            .as_str()
            .expect("file string")
            .to_owned()
    };

    assert_eq!(first_file_for(DuplicateSort::Impact), "impact.py");
    assert_eq!(first_file_for(DuplicateSort::Tokens), "tokens.py");
    assert_eq!(first_file_for(DuplicateSort::Lines), "lines.py");
    assert_eq!(first_file_for(DuplicateSort::Count), "count.py");
}

#[test]
fn cli_enforces_duplicate_flag_requirements() {
    assert!(Cli::try_parse_from(["bp", "report"]).is_ok());
    assert!(Cli::try_parse_from(["bp", "report", "--files"]).is_ok());
    assert!(Cli::try_parse_from(["bp", "report", "--dupe-sort", "lines"]).is_err());
    assert!(Cli::try_parse_from(["bp", "report", "--by-file"]).is_err());
    assert!(
        Cli::try_parse_from([
            "bp",
            "report",
            "--duplicates",
            "--dupe-sort",
            "lines",
            "--by-file",
            "--snippet",
            "--normalized"
        ])
        .is_ok()
    );
    assert!(Cli::try_parse_from(["bp", "diff", "--snippet", "--normalized"]).is_ok());
}

#[test]
fn by_file_rollup_counts_distinct_clusters_and_honors_top_and_json() {
    let spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");

    let block_one = "\
    alpha_1 = load_primary_data(request.user, request.tenant, config.mode)
    alpha_2 = normalize_primary(alpha_1, config.strict, config.region)
    alpha_3 = validate_primary(alpha_2, config.timeout, config.retries)
    alpha_out = persist_primary(alpha_1, alpha_2, alpha_3)";

    let block_two = "\
    beta_1 = build_audit_record(actor.id, actor.role, target.kind, target.id)
    beta_2 = sign_audit_record(beta_1, signer.key, signer.version)
    beta_3 = enqueue_audit_record(beta_2, queue.name, queue.priority)
    beta_out = confirm_audit_record(beta_1, beta_2, beta_3)";

    // `heavy.py` has 2 occurrences of block_one (1 cluster) + 1 occurrence of block_two (2nd cluster) = 12 duped lines, 2 clusters.
    let heavy_src = format!(
        "def h1(p1):\n    s1 = 101\n{block_one}\n    yield alpha_out\n\ndef h2(p2):\n    s2 = 202\n{block_one}\n    return alpha_out\n\ndef h3(p3):\n    s3 = 303\n{block_two}\n    yield beta_out\n"
    );
    // `light.py` has 1 occurrence of block_two = 4 duped lines, 1 cluster.
    let light_src = format!(
        "def l1(p4):\n    s4 = 404\n{block_two}\n    return beta_out\n\ndef unique(p5):\n    return p5 * 2\n"
    );
    // `clean.py` has 0 duplicates and must not appear in `--by-file`.
    let clean_src = "def clean(x):\n    return x * 2\n";

    let report = RepoReport::from_files_with_duplication(
        vec![
            analyze_source(Utf8Path::new("heavy.py"), spec, &heavy_src).expect("heavy"),
            analyze_source(Utf8Path::new("light.py"), spec, &light_src).expect("light"),
            analyze_source(Utf8Path::new("clean.py"), spec, clean_src).expect("clean"),
        ],
        DuplicationConfig::new(20, 4),
    );

    let mut text_buf = Vec::new();
    render(
        &report,
        RenderOptions::new(
            ViewMode::Duplicates,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_duplicate_layout(DuplicateLayout::ByFile),
        &mut text_buf,
    )
    .expect("render by-file text");
    let text = String::from_utf8(text_buf).expect("utf8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "header + 2 duplicated files:\n{text}");
    assert!(lines[0].contains("duped lines"));
    assert!(lines[0].contains("dupe %"));
    assert!(lines[0].contains("clusters"));
    assert!(lines[1].contains("heavy.py"));
    assert!(lines[2].contains("light.py"));
    assert!(!text.contains("clean.py"));

    let mut json_buf = Vec::new();
    render(
        &report,
        RenderOptions::new(
            ViewMode::Duplicates,
            OutputFormat::Json,
            MetricKind::Cognitive,
            Some(1),
        )
        .with_duplicate_layout(DuplicateLayout::ByFile),
        &mut json_buf,
    )
    .expect("render by-file json");
    let json: serde_json::Value = serde_json::from_slice(&json_buf).expect("valid json");
    assert!(json.get("duplicates").is_none());
    let rows = json["duplicate_files"]
        .as_array()
        .expect("duplicate_files array");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["path"], "heavy.py");
    assert_eq!(rows[0]["duplicated_lines"], 12);
    assert_eq!(rows[0]["clusters"], 2);
}

#[test]
fn normalized_mode_detects_python_type2_clones() {
    let py_spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");

    // Python Type-2 clone: renamed variables, attributes, strings, and numbers.
    let py_source = r#"
def fetch_customer(request):
    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)
    timeout_ms = 500
    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
        timeout=timeout_ms,
    ):
        return load_customer(client_id)

def fetch_invoice(ctx):
    org_account = getattr(ctx.session, "account", None)
    tenant_key = getattr(org_account, "tenant_id", None)
    deadline_ms = 1200
    with billing_call_context(
        source=BillingCallSource.BACKGROUND,
        tenant_key=str(tenant_key) if tenant_key else None,
        deadline=deadline_ms,
    ):
        return load_invoice(tenant_key)
"#;

    let exact_py = analyze_bytes_with_tokens(
        Utf8Path::new("type2.py"),
        py_spec,
        py_source.as_bytes(),
        TokenExtraction::Collect(TokenNormalization::Exact),
    )
    .expect("exact py");
    let exact_report = RepoReport::from_files_with_duplication(
        vec![exact_py],
        DuplicationConfig::new(35, 4).with_normalization(TokenNormalization::Exact),
    );
    assert_eq!(exact_report.duplication().clusters_count(), 0);

    let norm_py = analyze_bytes_with_tokens(
        Utf8Path::new("type2.py"),
        py_spec,
        py_source.as_bytes(),
        TokenExtraction::Collect(TokenNormalization::Normalized),
    )
    .expect("norm py");
    let norm_report = RepoReport::from_files_with_duplication(
        vec![norm_py],
        DuplicationConfig::new(35, 4).with_normalization(TokenNormalization::Normalized),
    );
    assert_eq!(norm_report.duplication().clusters_count(), 1);
    assert_eq!(
        norm_report.duplication().clusters()[0].occurrences().len(),
        2
    );
}

/// Imports, dicts, a verbatim style table, and a renamed function body, twice.
///
/// Imports and dicts that differ only in names or values look alike once normalized, but there
/// is no logic to extract. The style table repeats verbatim, so it stays a duplicate exactly as
/// without `--normalized`. The two fetch functions differ only in names and contain a branch, so
/// `--normalized` adds them. The second half is in a different order so neighboring blocks do
/// not chain into one long match.
const MIXED_NORMALIZATION_SOURCE: &str = r#"
from billing.models import Invoice
from billing.models import Payment
from billing.models import Refund
from billing.models import Credit
from billing.models import Ledger
from billing.models import Statement
from billing.models import Account

PRICES = {
    "basic": 10,
    "plus": 20,
    "pro": 30,
    "team": 40,
    "corp": 50,
    "max": 60,
    "ultra": 70,
    "mega": 80,
    "giga": 90,
}

HEADER_STYLE = [
    ("LEFTPADDING", (0, 0), (-1, -1), 0),
    ("RIGHTPADDING", (0, 0), (-1, -1), 0),
    ("TOPPADDING", (0, 0), (-1, -1), 0),
    ("BOTTOMPADDING", (0, 0), (-1, -1), 0),
]

def fetch_customer(request):
    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)
    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):
        return load_customer(client_id)

from orders.models import Order
from orders.models import Line
from orders.models import Shipment
from orders.models import Return
from orders.models import Coupon
from orders.models import Cart
from orders.models import Wishlist

def fetch_invoice(ctx):
    org_account = getattr(ctx.session, "account", None)
    tenant_key = getattr(org_account, "tenant_id", None)
    with billing_call_context(
        source=BillingCallSource.BACKGROUND,
        tenant_key=str(tenant_key) if tenant_key else None,
    ):
        return load_invoice(tenant_key)

FOOTER_STYLE = [
    ("LEFTPADDING", (0, 0), (-1, -1), 0),
    ("RIGHTPADDING", (0, 0), (-1, -1), 0),
    ("TOPPADDING", (0, 0), (-1, -1), 0),
    ("BOTTOMPADDING", (0, 0), (-1, -1), 0),
]

LIMITS = {
    "seats": 1,
    "projects": 2,
    "storage": 3,
    "exports": 4,
    "webhooks": 5,
    "tokens": 6,
    "domains": 7,
    "regions": 8,
    "backups": 9,
}
"#;

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn python_cluster_spans(
    source: &str,
    normalization: TokenNormalization,
) -> Vec<Vec<(usize, usize)>> {
    let py_spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");
    let file = analyze_bytes_with_tokens(
        Utf8Path::new("mixed.py"),
        py_spec,
        source.as_bytes(),
        TokenExtraction::Collect(normalization),
    )
    .expect("analyze");
    let report = RepoReport::from_files_with_duplication(
        vec![file],
        DuplicationConfig::new(35, 4).with_normalization(normalization),
    );
    let mut spans: Vec<Vec<(usize, usize)>> = report
        .duplication()
        .clusters()
        .iter()
        .map(|cluster| {
            cluster
                .occurrences()
                .iter()
                .map(|occ| (occ.start_line(), occ.end_line()))
                .collect()
        })
        .collect();
    spans.sort();
    spans
}

#[test]
fn normalized_mode_keeps_identical_copies_and_branching_logic_but_not_renamed_data() {
    let padding = vec![(22, 27), (55, 60)];
    assert_eq!(
        python_cluster_spans(MIXED_NORMALIZATION_SOURCE, TokenNormalization::Exact),
        vec![padding.clone()]
    );

    let normalized =
        python_cluster_spans(MIXED_NORMALIZATION_SOURCE, TokenNormalization::Normalized);
    assert_eq!(normalized.len(), 2, "{normalized:?}");
    assert!(normalized.contains(&padding), "{normalized:?}");
    let fetch = normalized
        .iter()
        .find(|spans| **spans != padding)
        .expect("fetch cluster");
    assert!(
        fetch[0].0 >= 29 && fetch[1].0 >= 46 && fetch[1].1 < 55,
        "expected the fetch bodies, got {fetch:?}"
    );
}

#[test]
fn branch_offsets_mark_the_deciding_keyword_or_operator() {
    let spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python");
    let compiled = spec.compiled().expect("compiled");
    // A boolean operator's node starts at its left operand; the branch is marked at `or`, so
    // a match ending at `first` does not count as containing it.
    let source = "x = first or second\nif ready:\n    go()\n";
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(compiled.ts_language())
        .expect("set language");
    let tree = parser.parse(source, None).expect("parse");
    let index = QueryIndex::build(compiled, &tree, source.as_bytes());

    let expected = [
        source.find(" or ").expect("or") + 1,
        source.find("if").expect("if"),
    ];
    assert_eq!(index.branch_offsets(), expected);
}

#[test]
fn normalized_mode_detects_rust_type2_clones_and_preserves_structure() {
    let rs_spec = registry().get(&LanguageSlug::new("rust")).expect("rust");

    // Rust Type-2 clone with renamed idents, numbers, strings, and char literals;
    // plus a third function changing operators (`-` vs `+`) and control flow (`while` vs `if`),
    // which must NOT match.
    let rs_source = r#"
fn process_orders(items: &[i32]) -> i32 {
    let mut sum = 0;
    let tag = "orders";
    let marker = 'a';
    for &item in items {
        if item > 10 && marker != 'x' {
            sum += item * 2 + tag.len() as i32;
        }
    }
    sum
}

fn process_refunds(records: &[i32]) -> i32 {
    let mut total = 100;
    let label = "refunds";
    let flag = 'z';
    for &rec in records {
        if rec > 99 && flag != 'q' {
            total += rec * 7 + label.len() as i32;
        }
    }
    total
}

fn different_structure(entries: &[i32]) -> i32 {
    let mut acc = 7;
    let heading = "audit";
    let sentinel = 'm';
    let mut idx = 0;
    while idx < entries.len() {
        let entry = entries[idx];
        if entry < 42 || sentinel == 'k' {
            acc -= entry / 3 - heading.len() as i32;
        }
        idx += 1;
    }
    acc
}
"#;

    let rs_exact = analyze_bytes_with_tokens(
        Utf8Path::new("orders.rs"),
        rs_spec,
        rs_source.as_bytes(),
        TokenExtraction::Collect(TokenNormalization::Exact),
    )
    .expect("rs exact");
    assert_eq!(
        RepoReport::from_files_with_duplication(
            vec![rs_exact],
            DuplicationConfig::new(35, 4).with_normalization(TokenNormalization::Exact),
        )
        .duplication()
        .clusters_count(),
        0
    );

    let rs_norm = analyze_bytes_with_tokens(
        Utf8Path::new("orders.rs"),
        rs_spec,
        rs_source.as_bytes(),
        TokenExtraction::Collect(TokenNormalization::Normalized),
    )
    .expect("rs norm");
    let rs_norm_report = RepoReport::from_files_with_duplication(
        vec![rs_norm],
        DuplicationConfig::new(35, 4).with_normalization(TokenNormalization::Normalized),
    );
    assert_eq!(rs_norm_report.duplication().clusters_count(), 1);
    let funcs: Vec<Option<&str>> = rs_norm_report.duplication().clusters()[0]
        .occurrences()
        .iter()
        .map(|o| o.function())
        .collect();
    assert_eq!(funcs, vec![Some("process_orders"), Some("process_refunds")]);
}

#[test]
fn config_and_cli_enable_normalized_duplication_and_diff_against_untouched() {
    let dir = init_git_repo();
    let root = dir.path();

    std::fs::write(
        root.join(".bp.toml"),
        "[duplicates]\nmin_tokens = 30\nmin_lines = 4\nnormalized = true\n",
    )
    .expect("write .bp.toml");
    std::fs::write(
        root.join("untouched.py"),
        r"def load_orders(request):
    user_profile = getattr(request.user, 'profile', None)
    client_id = getattr(user_profile, 'client_id', None)
    with propmix_call_context(
        source=PropMixCallSource.INTERACTIVE,
        client_id=str(client_id) if client_id else None,
    ):
        return fetch_orders(client_id)
",
    )
    .expect("write untouched.py");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    // Add a Type-2 clone with renamed identifiers and string literals.
    std::fs::write(
        root.join("added.py"),
        r#"def load_invoices(ctx):
    org_account = getattr(ctx.session, "account", None)
    tenant_id = getattr(org_account, "tenant_id", None)
    with billing_call_context(
        source=BillingCallSource.BACKGROUND,
        tenant_id=str(tenant_id) if tenant_id else None,
    ):
        return fetch_invoices(tenant_id)
"#,
    )
    .expect("write added.py");

    let root_utf8 = Utf8PathBuf::from_path_buf(root.to_path_buf()).expect("utf8");
    let config = load_config(&root_utf8, None).expect("load config");
    assert_eq!(
        config.duplication().normalization(),
        TokenNormalization::Normalized
    );

    // Omitting `--normalized` on the CLI must preserve `[duplicates].normalized = true` from config.
    let cli = Cli::try_parse_from(["bp", "report", "--duplicates"]).expect("parse cli");
    let BpCommand::Report(report_args) = cli.subcommand() else {
        panic!("expected report command");
    };
    let walk_from_cli = report_args
        .analysis()
        .walk_options(&config)
        .expect("walk options");
    assert_eq!(
        walk_from_cli.duplication_mode(),
        DuplicationMode::Enabled(
            DuplicationConfig::new(30, 4).with_normalization(TokenNormalization::Normalized)
        )
    );

    let report = analyze_paths(std::slice::from_ref(&root_utf8), registry(), &walk_from_cli)
        .expect("analyze normalized");
    assert_eq!(report.duplication().clusters_count(), 1);

    // `bp diff` with normalized mode catches the Type-2 clone against `untouched.py`.
    let diff = analyze_diff(&[root_utf8], "HEAD", registry(), &walk_from_cli).expect("diff");
    assert_eq!(diff.duplicates().len(), 1);
    let funcs: Vec<Option<&str>> = diff.duplicates()[0]
        .occurrences()
        .iter()
        .map(|o| o.function())
        .collect();
    assert_eq!(funcs, vec![Some("load_invoices"), Some("load_orders")]);
}

#[test]
fn languages_detected_in_parallel_report_what_one_thread_reports() {
    let root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures/tree");
    for normalization in [TokenNormalization::Exact, TokenNormalization::Normalized] {
        let config = DuplicationConfig::default().with_normalization(normalization);
        let detect = |options: WalkOptions| {
            let options = options.with_duplication(config);
            let report =
                analyze_paths(std::slice::from_ref(&root), registry(), &options).expect("walk");
            report.duplication().clone()
        };

        let one = detect(WalkOptions::new(HashSet::new()).with_threads(NonZeroUsize::MIN));
        let languages: HashSet<&str> = one
            .clusters()
            .iter()
            .map(DuplicateCluster::language)
            .collect();
        assert!(languages.len() > 1, "{normalization:?}: {languages:?}");

        let one = serde_json::to_string(&one).expect("serialize");
        let four = NonZeroUsize::new(4).expect("nonzero");
        for options in [
            WalkOptions::new(HashSet::new()).with_threads(four),
            WalkOptions::new(HashSet::new()),
        ] {
            let many = serde_json::to_string(&detect(options)).expect("serialize");
            assert_eq!(one, many, "{normalization:?}");
        }
    }
}

#[test]
fn normalized_mode_keeps_a_copy_of_branching_logic_inside_macro_arguments() {
    // Inside `assert!(...)` the operators are plain tokens, not a boolean expression, so the
    // second copy has no branch of its own. It still copies the first one's branching logic.
    const SOURCE: &str = r#"pub fn order_is_priority(order: &Order) -> bool {
    order.total(1) > limit(2)
        && order.region(3) == home(4)
        || order.weight(5) < cap(6)
        && order.items(7) >= floor(8)
        || order.flags(9) != mask(10)
}

pub const BANNER: &str = "billing";

pub fn check_shipment(shipment: &Shipment) {
    assert!(
        shipment.cost(11) > budget(12)
            && shipment.zone(13) == depot(14)
            || shipment.mass(15) < quota(16)
            && shipment.boxes(17) >= minimum(18)
            || shipment.marks(19) != filter(20)
    );
}
"#;
    let rs_spec = registry().get(&LanguageSlug::new("rust")).expect("rust");
    let file = analyze_bytes_with_tokens(
        Utf8Path::new("orders.rs"),
        rs_spec,
        SOURCE.as_bytes(),
        TokenExtraction::Collect(TokenNormalization::Normalized),
    )
    .expect("analyze");
    let report = RepoReport::from_files_with_duplication(
        vec![file],
        DuplicationConfig::new(30, 4).with_normalization(TokenNormalization::Normalized),
    );

    let spans: Vec<Vec<(usize, usize)>> = report
        .duplication()
        .clusters()
        .iter()
        .map(|cluster| {
            cluster
                .occurrences()
                .iter()
                .map(|occ| (occ.start_line(), occ.end_line()))
                .collect()
        })
        .collect();
    assert_eq!(spans, vec![vec![(2, 6), (13, 17)]]);
}
