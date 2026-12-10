use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

use backpressure::config::load_config;
use backpressure::diff::analyze_diff;
use backpressure::dupes::DuplicationConfig;
use backpressure::error::Error;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::metrics::MetricKind;
use backpressure::metrics::RepoReport;
use backpressure::metrics::analyze_source;
use backpressure::report::ColorPreference;
use backpressure::report::OutputFormat;
use backpressure::report::RenderOptions;
use backpressure::report::ViewMode;
use backpressure::report::render;
use backpressure::report::render_diff;
use backpressure::walk::WalkOptions;
use backpressure::walk::analyze_paths;
use camino::Utf8Path;
use camino::Utf8PathBuf;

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
