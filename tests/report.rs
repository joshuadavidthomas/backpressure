use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::sync::LazyLock;

use backpressure::cli::Cli;
use backpressure::cli::CommandMode;
use backpressure::config::load_config;
use backpressure::dupes::DuplicationConfig;
use backpressure::dupes::DuplicationMode;
use backpressure::error::Error;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::metrics::FileMetrics;
use backpressure::metrics::MetricKind;
use backpressure::metrics::RepoReport;
use backpressure::metrics::analyze_source;
use backpressure::report::ColorPreference;
use backpressure::report::MetricFilters;
use backpressure::report::OutputFormat;
use backpressure::report::RenderOptions;
use backpressure::report::ViewMode;
use backpressure::report::render;
use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::CommandFactory;
use clap::Parser;
use num_bigint::BigUint;
use serde_json::Value;

#[path = "support/registry.rs"]
mod support;

static PACKS: LazyLock<Result<LanguageRegistry, Error>> =
    LazyLock::new(|| support::pack_registry(&["rust", "python"]));

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn registry() -> &'static LanguageRegistry {
    PACKS.as_ref().expect("rust and python packs should load")
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn analyze(path: &str, slug: &str, source: &str) -> FileMetrics {
    let spec = registry()
        .get(&LanguageSlug::new(slug))
        .expect("pack language should exist");
    analyze_source(Utf8Path::new(path), spec, source).expect("sample should parse")
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn render_str(report: &RepoReport, options: RenderOptions) -> String {
    let mut out = Vec::new();
    render(report, options.with_color(ColorPreference::Never), &mut out)
        .expect("render should succeed");
    String::from_utf8(out).expect("utf8 output")
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn render_json(report: &RepoReport, options: RenderOptions) -> Value {
    let raw = render_str(report, options);
    serde_json::from_str(&raw).expect("valid json output")
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn make_rust_fn(name: &str, if_count: usize) -> String {
    let mut src = format!("fn {name}(x: i32) -> i32 {{\n    let mut n = 0;\n");
    for idx in 0..if_count {
        writeln!(src, "    if x == {idx} {{ n += 1; }}").expect("string write");
    }
    src.push_str("    n\n}\n");
    src
}

#[test]
fn cli_definitions_are_valid_and_enforce_view_conflicts() {
    Cli::command().debug_assert();

    assert!(Cli::try_parse_from(["bp", "report", "--dirs", "--depth", "1"]).is_ok());
    assert!(Cli::try_parse_from(["bp", "report", "--depth", "1"]).is_err());
    assert!(Cli::try_parse_from(["bp", "report", "--dirs", "--files"]).is_err());
    assert!(Cli::try_parse_from(["bp", "report", "--dirs", "--metric", "cognitive"]).is_err());
    assert!(Cli::try_parse_from(["bp", "report", "--metric", "npath", "--functions"]).is_err());
    assert!(Cli::try_parse_from(["bp", "report", "--metric", "lines", "--duplicates"]).is_err());

    let parsed = Cli::try_parse_from([
        "bp",
        "report",
        "--functions",
        "--min-cognitive",
        "5",
        "--min-cyclomatic",
        "3",
        "--min-nesting",
        "2",
        "--min-exits",
        "2",
        "--min-lines",
        "10",
    ])
    .expect("threshold filter flags should parse");

    let CommandMode::Report(args) = parsed.command_mode() else {
        panic!("expected report command");
    };
    assert_eq!(args.view(), ViewMode::Functions);
    assert_eq!(
        args.metric_filters(),
        MetricFilters::new()
            .with_min_cognitive(5)
            .with_min_cyclomatic(3)
            .with_min_nesting(2)
            .with_min_exits(2)
            .with_min_lines(10)
    );
}

#[test]
fn report_walk_options_control_duplication_and_min_lines_target() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let config = load_config(&root, None).expect("load config");

    let dirs_cli =
        Cli::try_parse_from(["bp", "report", "--dirs", "--min-lines", "8"]).expect("parse --dirs");
    let CommandMode::Report(dirs_args) = dirs_cli.command_mode() else {
        panic!("expected report");
    };
    assert_eq!(
        dirs_args
            .walk_options(&config)
            .expect("walk options")
            .duplication_mode(),
        DuplicationMode::Enabled(DuplicationConfig::default().with_min_lines(8))
    );

    let metric_text_cli =
        Cli::try_parse_from(["bp", "report", "--metric", "cognitive", "--min-lines", "25"])
            .expect("parse --metric");
    let CommandMode::Report(metric_text_args) = metric_text_cli.command_mode() else {
        panic!("expected report");
    };
    assert_eq!(
        metric_text_args
            .walk_options(&config)
            .expect("walk options")
            .duplication_mode(),
        DuplicationMode::Disabled
    );

    let metric_json_cli = Cli::try_parse_from([
        "bp",
        "report",
        "--metric",
        "cognitive",
        "--min-lines",
        "25",
        "--json",
    ])
    .expect("parse --metric --json");
    let CommandMode::Report(metric_json_args) = metric_json_cli.command_mode() else {
        panic!("expected report");
    };
    assert_eq!(
        metric_json_args
            .walk_options(&config)
            .expect("walk options")
            .duplication_mode(),
        DuplicationMode::Enabled(DuplicationConfig::default())
    );
}

#[test]
fn overview_computes_nearest_rank_percentiles_including_biguint_npath() {
    // 20 functions with cognitive 0..=19 and the last one also having 70 sequential ifs (2^70 paths).
    let mut source = String::new();
    for idx in 0..19 {
        source.push_str(&make_rust_fn(&format!("f{idx:02}"), idx));
    }
    source.push_str(&make_rust_fn("huge", 70));

    let file = analyze("src/dist.rs", "rust", &source);
    let report = RepoReport::from_files(vec![file]);

    assert_eq!(report.functions(), 20);
    // Sorted cognitive: [0, 1, ..., 18, 70] -> ceil(0.50*20)=10th -> 9, ceil(0.95*20)=19th -> 18.
    assert_eq!(report.cognitive().p50(), Some("9"));
    assert_eq!(report.cognitive().p95(), Some("18"));
    assert_eq!(report.cognitive().max(), "70");

    // Sorted npath: [2^0, 2^1, ..., 2^18, 2^70] -> p50 = 2^9 = 512, p95 = 2^18 = 262144, max = 2^70.
    let expected_max = (BigUint::from(1u8) << 70usize).to_string();
    assert_eq!(report.npath().p50(), Some("512"));
    assert_eq!(report.npath().p95(), Some("262144"));
    assert_eq!(report.npath().max(), expected_max);

    let json = render_json(
        &report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
    );
    assert_eq!(json["complexity"]["cognitive"]["p50"], "9");
    assert_eq!(json["complexity"]["cognitive"]["p95"], "18");
    assert_eq!(json["complexity"]["npath"]["p50"], "512");
    assert_eq!(json["complexity"]["npath"]["p95"], "262144");
    assert_eq!(json["complexity"]["npath"]["max"], expected_max);

    let text = render_str(
        &report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        ),
    );
    assert!(text.contains("p50"));
    assert!(text.contains("p95"));
    assert!(text.contains("262,144"));

    // Empty report uses None / null in JSON and `-` in overview text.
    let empty = RepoReport::from_files(Vec::new());
    assert_eq!(empty.cognitive().p50(), None);
    assert_eq!(empty.cognitive().p95(), None);
    let empty_text = render_str(
        &empty,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        ),
    );
    let cog_cols: Vec<&str> = empty_text
        .lines()
        .find(|line| line.trim_start().starts_with("cognitive"))
        .expect("cognitive row")
        .split_whitespace()
        .collect();
    assert_eq!(cog_cols, ["cognitive", "0", "0.0", "-", "-", "0", "-"]);
}

#[test]
fn overview_language_table_includes_cognitive_and_duplication_pct() {
    let dup_block = r"
    let step_one = input.wrapping_add(11);
    let step_two = step_one.wrapping_mul(3);
    let step_three = step_two.wrapping_sub(7);
    let step_four = step_three ^ 0x55;
    let step_five = step_four.wrapping_add(step_one);
    let step_six = step_five.wrapping_mul(5);
";
    let rust_src = format!(
        "fn dup_a(input: i32) -> i32 {{\n{dup_block}\n    if step_six > 0 {{\n        if step_five > 0 {{ return step_six; }}\n    }}\n    step_four\n}}\n\
         fn dup_b(input: i32) -> i32 {{\n{dup_block}\n    step_six\n}}\n"
    );
    let py_src = "def simple(x):\n    if x > 0:\n        return x\n    return 0\n";

    let rs_file = analyze("src/lib.rs", "rust", &rust_src);
    let py_file = analyze("scripts/tool.py", "python", py_src);
    let report = RepoReport::from_files_with_duplication(
        vec![rs_file, py_file],
        DuplicationConfig::new(20, 4),
    );

    let langs = report.languages();
    assert_eq!(langs.len(), 2);

    let py = langs
        .iter()
        .find(|lang| lang.language() == "python")
        .expect("python summary");
    assert_eq!(py.max_cognitive(), 1);
    assert!((py.avg_cognitive() - 1.0).abs() < 1e-9);
    assert!((py.duplication_pct() - 0.0).abs() < 1e-9);

    let rs = langs
        .iter()
        .find(|lang| lang.language() == "rust")
        .expect("rust summary");
    assert_eq!(rs.max_cognitive(), 3);
    assert!((rs.avg_cognitive() - 1.5).abs() < 1e-9);
    assert!(
        rs.duplication_pct() > 0.0,
        "expected positive rust duplication_pct, got {}",
        rs.duplication_pct()
    );

    let text = render_str(
        &report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        ),
    );
    assert!(text.contains("avg cog"));
    assert!(text.contains("max cog"));
    assert!(text.contains("dup%"));
    assert!(text.contains("0.0%"));

    let json = render_json(
        &report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
    );
    let json_langs = json["overview"]["languages"]
        .as_array()
        .expect("languages array");
    assert_eq!(json_langs.len(), 2);
    assert!(json_langs[0]["avg_cognitive"].is_number());
    assert!(json_langs[0]["max_cognitive"].is_number());
    assert!(json_langs[0]["duplication_pct"].is_number());
}

#[test]
fn dirs_view_groups_by_depth_and_computes_per_dir_duplication() {
    let dup_block = r"
    let alpha = x.wrapping_add(11);
    let beta = alpha.wrapping_mul(3);
    let gamma = beta.wrapping_sub(7);
    let delta = gamma ^ 0x55;
    let epsilon = delta.wrapping_add(alpha);
    let zeta = epsilon.wrapping_mul(5);
";
    let root_file = analyze("build.rs", "rust", "fn main() { if true { let _ = 1; } }\n");
    let deep_a = analyze(
        "src/engine/core/a.rs",
        "rust",
        &format!(
            "fn run_a(x: i32) -> i32 {{\n{dup_block}\n    if zeta > 0 {{ if epsilon > 0 {{ return zeta; }} }}\n    delta\n}}\n"
        ),
    );
    let deep_b = analyze(
        "./src/engine/util/b.rs",
        "rust",
        &format!("fn run_b(x: i32) -> i32 {{\n{dup_block}\n    zeta\n}}\n"),
    );
    let other = analyze(
        "src/cli/args.rs",
        "rust",
        "fn parse(x: i32) -> i32 { if x > 0 { 1 } else { 0 } }\n",
    );

    let report = RepoReport::from_files_with_duplication(
        vec![root_file, deep_a, deep_b, other],
        DuplicationConfig::new(20, 4),
    );

    // Default depth 2 groups `src/engine/core/a.rs` and `./src/engine/util/b.rs` under `src/engine`.
    let json_d2 = render_json(
        &report,
        RenderOptions::new(
            ViewMode::Dirs,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
    );
    let dirs_d2 = json_d2["dirs"].as_array().expect("dirs array");
    assert_eq!(dirs_d2.len(), 3);
    assert_eq!(dirs_d2[0]["dir"], "src/engine");
    assert_eq!(dirs_d2[0]["files"], 2);
    assert_eq!(dirs_d2[0]["functions"], 2);
    assert_eq!(dirs_d2[0]["total_cognitive"], 3);
    assert_eq!(dirs_d2[0]["max_cognitive"], 3);
    assert_eq!(dirs_d2[0]["max_nesting"], 2);
    assert!(
        dirs_d2[0]["duplicated_lines"].as_u64().expect("u64") > 0,
        "expected per-dir duplicated lines for src/engine"
    );
    assert!(
        dirs_d2[0]["duplication_pct"].as_f64().expect("f64") > 0.0,
        "expected positive per-dir duplication_pct"
    );

    // Root file groups under `.`.
    assert!(dirs_d2.iter().any(|row| row["dir"] == "."));

    // Depth 1 collapses all `src/**` under `src`, leaving 2 buckets (`src` and `.`).
    let json_d1 = render_json(
        &report,
        RenderOptions::new(
            ViewMode::Dirs,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        )
        .with_dir_depth(NonZeroUsize::MIN),
    );
    let dirs_d1 = json_d1["dirs"].as_array().expect("dirs array");
    assert_eq!(dirs_d1.len(), 2);
    assert_eq!(dirs_d1[0]["dir"], "src");
    assert_eq!(dirs_d1[0]["files"], 3);
    assert_eq!(dirs_d1[1]["dir"], ".");
    assert_eq!(dirs_d1[1]["files"], 1);

    // `--top 1` truncates dirs, and text output includes headers and directory paths.
    let text_top1 = render_str(
        &report,
        RenderOptions::new(
            ViewMode::Dirs,
            OutputFormat::Text,
            MetricKind::Cognitive,
            Some(1),
        ),
    );
    assert!(text_top1.contains("max cog"));
    assert!(text_top1.contains("dup%"));
    assert!(text_top1.contains("src/engine"));
    assert!(!text_top1.contains("src/cli"));
}

#[test]
fn metric_view_renders_distribution_bands_and_default_top_20() {
    let mut source = String::new();
    for idx in 0..25 {
        source.push_str(&make_rust_fn(&format!("fn_{idx:02}"), idx));
    }
    let file = analyze("src/many.rs", "rust", &source);
    let report = RepoReport::from_files(vec![file]);

    // Default `--top` for `--metric` is 20 even when 25 functions exist.
    let json = render_json(
        &report,
        RenderOptions::new(
            ViewMode::Metric(MetricKind::Cognitive),
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
    );
    let metric = &json["metric"];
    assert_eq!(metric["metric"], "cognitive");
    assert_eq!(metric["count"], 25);
    assert_eq!(metric["p50"], "12");
    assert_eq!(metric["p75"], "18");
    assert_eq!(metric["p90"], "22");
    assert_eq!(metric["p95"], "23");
    assert_eq!(metric["p99"], "24");
    assert_eq!(metric["max"], "24");
    assert_eq!(metric["functions"].as_array().expect("functions").len(), 20);
    assert_eq!(metric["functions"][0]["name"], "fn_24");

    let band_sum: u64 = metric["bands"]
        .as_array()
        .expect("bands")
        .iter()
        .map(|band| band["count"].as_u64().expect("count"))
        .sum();
    assert_eq!(band_sum, 25);

    // Explicit `--top 3` overrides default 20.
    let text = render_str(
        &report,
        RenderOptions::new(
            ViewMode::Metric(MetricKind::Cognitive),
            OutputFormat::Text,
            MetricKind::Cognitive,
            Some(3),
        ),
    );
    assert!(text.contains("Metric: cognitive (25 functions)"));
    assert!(text.contains("Bands"));
    assert!(text.contains("Worst (top 3)"));
    assert!(text.contains("fn_24"));
    assert!(text.contains("fn_22"));
    assert!(!text.contains("fn_21"));

    // NPath metric handles BigUint values > u64::MAX cleanly.
    let huge_file = analyze("src/huge.rs", "rust", &make_rust_fn("huge", 70));
    let huge_report = RepoReport::from_files(vec![huge_file]);
    let huge_json = render_json(
        &huge_report,
        RenderOptions::new(
            ViewMode::Metric(MetricKind::NPath),
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
    );
    let expected = (BigUint::from(1u8) << 70usize).to_string();
    assert_eq!(huge_json["metric"]["max"], expected);
    assert_eq!(huge_json["metric"]["p99"], expected);
    assert_eq!(huge_json["metric"]["bands"][4]["label"], "1,001+");
    assert_eq!(huge_json["metric"]["bands"][4]["count"], 1);
}

#[test]
fn threshold_filters_apply_to_functions_metric_and_files_views() {
    let small_file = analyze(
        "src/small.rs",
        "rust",
        "fn tiny(x: i32) -> i32 {\n    x + 1\n}\n",
    );
    let medium_file = analyze(
        "src/medium.rs",
        "rust",
        r"
fn branchy(x: i32) -> i32 {
    if x > 0 {
        if x > 10 {
            return x;
        }
    }
    if x < 0 {
        return -1;
    }
    0
}

fn plain(x: i32) -> i32 {
    x
}
",
    );
    // Long file with only simple functions (tests `--min-lines` against file lines when alone).
    let mut long_simple_src = String::from("fn linear() -> i32 {\n    let mut a = 0;\n");
    for _ in 0..25 {
        long_simple_src.push_str("    a += 1;\n");
    }
    long_simple_src.push_str("    a\n}\n");
    let long_file = analyze("src/long_simple.rs", "rust", &long_simple_src);

    let report = RepoReport::from_files(vec![small_file, medium_file, long_file]);

    // `--functions` filtered by `--min-cognitive 4 --min-nesting 2 --min-exits 3` keeps only `branchy`.
    let fn_filters = MetricFilters::new()
        .with_min_cognitive(4)
        .with_min_nesting(2)
        .with_min_exits(3);
    let fns_json = render_json(
        &report,
        RenderOptions::new(
            ViewMode::Functions,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        )
        .with_filters(fn_filters),
    );
    let fns = fns_json["functions"].as_array().expect("functions");
    assert_eq!(fns.len(), 1);
    assert_eq!(fns[0]["name"], "branchy");

    // `--metric cognitive` with `--min-cognitive 4` filters distribution, bands, and worst table.
    let metric_json = render_json(
        &report,
        RenderOptions::new(
            ViewMode::Metric(MetricKind::Cognitive),
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        )
        .with_filters(MetricFilters::new().with_min_cognitive(4)),
    );
    assert_eq!(metric_json["metric"]["count"], 1);
    assert_eq!(metric_json["metric"]["functions"][0]["name"], "branchy");

    // `--metric` with unmatched filter renders clean empty state.
    let empty_metric_text = render_str(
        &report,
        RenderOptions::new(
            ViewMode::Metric(MetricKind::Cognitive),
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_filters(MetricFilters::new().with_min_cognitive(999)),
    );
    assert!(empty_metric_text.contains("Metric: cognitive (0 functions)"));
    assert!(empty_metric_text.contains("No matching functions."));

    // `--files` with only `--min-lines 20` filters by total file lines (keeps only `src/long_simple.rs`).
    let files_lines_only = render_json(
        &report,
        RenderOptions::new(ViewMode::Files, OutputFormat::Json, MetricKind::Lines, None)
            .with_filters(MetricFilters::new().with_min_lines(20)),
    );
    let rows_lines = files_lines_only["files"].as_array().expect("files");
    assert_eq!(rows_lines.len(), 1);
    assert_eq!(rows_lines[0]["path"], "src/long_simple.rs");

    // `--files` with `--min-cognitive 4` keeps files containing at least one matching function (`src/medium.rs`).
    let files_cog = render_json(
        &report,
        RenderOptions::new(
            ViewMode::Files,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        )
        .with_filters(MetricFilters::new().with_min_cognitive(4)),
    );
    let rows_cog = files_cog["files"].as_array().expect("files");
    assert_eq!(rows_cog.len(), 1);
    assert_eq!(rows_cog[0]["path"], "src/medium.rs");
}
