use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::sync::LazyLock;

use backpressure::cli::Cli;
use backpressure::cli::Command;
use backpressure::cli::ReportArgs;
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
use backpressure::render;
use backpressure::render::ColorPreference;
use backpressure::render::MetricFilters;
use backpressure::render::OutputFormat;
use backpressure::render::RenderOptions;
use backpressure::render::ViewMode;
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
    render::report(report, options.with_color(ColorPreference::Never), &mut out)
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

#[expect(clippy::expect_used, clippy::panic, reason = "Integration test helper")]
fn with_report_args<T>(args: &[&str], check: impl FnOnce(&ReportArgs) -> T) -> T {
    let cli = Cli::try_parse_from(["bp", "report"].iter().chain(args)).expect("parse report");
    let Command::Report(args) = cli.subcommand() else {
        panic!("expected report command");
    };
    check(args)
}

#[test]
fn by_chooses_the_view() {
    Cli::command().debug_assert();

    for (args, view) in [
        (&[][..], ViewMode::Overview),
        (&["--by", "dir"], ViewMode::Dirs),
        (&["--by", "file"], ViewMode::Files),
        (&["--by", "function"], ViewMode::Functions),
        (&["--by", "range"], ViewMode::Ranges),
    ] {
        assert_eq!(with_report_args(args, ReportArgs::view), view, "{args:?}");
    }
}

#[test]
fn row_options_need_by() {
    for option in [
        &["--sort", "nesting"][..],
        &["--top", "3"],
        &["--all"],
        &["--depth", "1"],
        &["--min-cognitive", "5"],
        &["--min-cyclomatic", "5"],
        &["--min-nesting", "5"],
        &["--min-exits", "5"],
        &["--min-lines", "5"],
    ] {
        let args = ["bp", "report"].iter().chain(option);
        assert!(Cli::try_parse_from(args).is_err(), "{option:?}");
    }
    assert!(
        Cli::try_parse_from(["bp", "report", "--by", "file", "--top", "3", "--all"]).is_err(),
        "--top and --all conflict"
    );
}

#[test]
fn options_for_another_unit_are_usage_errors() {
    let error = |args: &[&str]| {
        with_report_args(args, |args| {
            args.render_options(ColorPreference::Never)
                .expect_err("option should not apply")
                .to_string()
        })
    };
    assert_eq!(
        error(&["--by", "dir", "--min-nesting", "4"]),
        "`--min-nesting` needs `--by file`, `--by function`, or `--by range`"
    );
    for option in [&["--sort", "nesting"][..], &["--top", "3"], &["--all"]] {
        let args: Vec<&str> = ["--by", "range"].iter().chain(option).copied().collect();
        assert_eq!(
            error(&args),
            format!(
                "`{}` needs `--by dir`, `--by file`, or `--by function`",
                option[0]
            )
        );
    }
    assert_eq!(
        error(&["--by", "function", "--depth", "1"]),
        "`--depth` needs `--by dir`"
    );
}

#[test]
fn threshold_options_become_filters() {
    let args = [
        "--by",
        "function",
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
    ];
    assert_eq!(
        with_report_args(&args, ReportArgs::metric_filters),
        MetricFilters::new()
            .with_min_cognitive(5)
            .with_min_cyclomatic(3)
            .with_min_nesting(2)
            .with_min_exits(2)
            .with_min_lines(10)
    );
}

#[test]
fn duplicates_are_detected_only_for_output_that_shows_them() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let config = load_config(&root, None).expect("load config");
    let enabled = DuplicationMode::Enabled(DuplicationConfig::default());

    for (args, mode) in [
        (&[][..], enabled),
        (&["--by", "dir"], enabled),
        (&["--by", "file"], DuplicationMode::Disabled),
        (&["--by", "function"], DuplicationMode::Disabled),
        (&["--by", "range"], DuplicationMode::Disabled),
        // The JSON totals include duplication. `--min-lines` is about functions here, so it
        // leaves the size of a duplicate alone.
        (
            &["--by", "function", "--min-lines", "25", "--json"],
            enabled,
        ),
    ] {
        let options = with_report_args(args, |args| args.walk_options(&config));
        assert_eq!(
            options.expect("walk options").duplication_mode(),
            mode,
            "{args:?}"
        );
    }
}

#[test]
fn text_shows_ten_rows_by_default_and_says_how_many_there_are() {
    let source: String = (0..25)
        .map(|idx| make_rust_fn(&format!("fn_{idx:02}"), idx))
        .collect();
    let report = RepoReport::from_files(vec![analyze("src/many.rs", "rust", &source)]);
    let render = |args: &[&str]| {
        let options = with_report_args(args, |args| args.render_options(ColorPreference::Never));
        render_str(&report, options.expect("render options"))
    };

    let default = render(&["--by", "function"]);
    assert!(default.contains("fn_15"), "{default}");
    assert!(!default.contains("fn_14"), "{default}");
    assert!(
        default.ends_with("\n\nShowing 10 of 25 functions. --all shows every one.\n"),
        "{default}"
    );

    let top = render(&["--by", "function", "--top", "3"]);
    assert!(top.contains("Showing 3 of 25 functions."), "{top}");

    // The total counts the functions that pass the thresholds, not every function.
    let filtered = render(&["--by", "function", "--min-cognitive", "13"]);
    assert!(
        filtered.contains("Showing 10 of 12 functions."),
        "{filtered}"
    );

    let all = render(&["--by", "function", "--all"]);
    assert!(all.contains("fn_00"), "{all}");
    assert!(!all.contains("Showing"), "{all}");

    let json: Value =
        serde_json::from_str(&render(&["--by", "function", "--json"])).expect("valid json");
    assert_eq!(json["functions"].as_array().map(Vec::len), Some(25));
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
fn ranges_count_the_functions_in_each_range_of_every_metric() {
    // Cognitive complexity 0 to 24, one function each. `fn_N` has 2^N paths, and `huge` has too
    // many for a `u64`.
    let mut source: String = (0..25)
        .map(|idx| make_rust_fn(&format!("fn_{idx:02}"), idx))
        .collect();
    source.push_str(&make_rust_fn("huge", 70));
    let report = RepoReport::from_files(vec![analyze("src/many.rs", "rust", &source)]);
    let render = |args: &[&str]| {
        let options = with_report_args(args, |args| args.render_options(ColorPreference::Never));
        render_str(&report, options.expect("render options"))
    };

    insta::assert_snapshot!("ranges_text", render(&["--by", "range"]));

    let json: Value =
        serde_json::from_str(&render(&["--by", "range", "--json"])).expect("valid json");
    let ranges = json["ranges"].as_object().expect("ranges");
    assert_eq!(ranges.len(), 6);
    for (metric, rows) in ranges {
        let counts = rows.as_array().expect("rows").iter();
        let total: u64 = counts.filter_map(|row| row["functions"].as_u64()).sum();
        assert_eq!(total, 26, "{metric}");
    }
    let last = &ranges["npath"][4];
    assert_eq!(last["min"], 1001);
    assert_eq!(last["max"], Value::Null);
    assert_eq!(last["functions"], 16);

    // Thresholds choose which functions are counted, and the shares are of those.
    let filtered = render(&["--by", "range", "--min-cognitive", "16"]);
    assert!(
        filtered.starts_with(
            "\
Functions by range (10 of 26)

cognitive
  0      0   0.0%
  1-5    0   0.0%
  6-15   0   0.0%
  16-30  9   90.0%
  31+    1   10.0%
"
        ),
        "{filtered}"
    );
    assert_eq!(
        render(&["--by", "range", "--min-cognitive", "999"]),
        "No matching functions.\n"
    );
}

#[test]
fn threshold_filters_apply_to_functions_and_files_views() {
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
    // One long but simple function.
    let mut long_simple_src = String::from("fn linear() -> i32 {\n    let mut a = 0;\n");
    for _ in 0..25 {
        long_simple_src.push_str("    a += 1;\n");
    }
    long_simple_src.push_str("    a\n}\n");
    let long_file = analyze("src/long_simple.rs", "rust", &long_simple_src);

    let report = RepoReport::from_files(vec![small_file, medium_file, long_file]);

    // `--by function` filtered by `--min-cognitive 4 --min-nesting 2 --min-exits 3` keeps only `branchy`.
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

    // Thresholds nothing meets say so instead of printing an empty table.
    for (view, message) in [
        (ViewMode::Functions, "No matching functions.\n"),
        (ViewMode::Files, "No matching files.\n"),
    ] {
        let text = render_str(
            &report,
            RenderOptions::new(view, OutputFormat::Text, MetricKind::Cognitive, None)
                .with_filters(MetricFilters::new().with_min_cognitive(999)),
        );
        assert_eq!(text, message);
    }

    // `--by file --min-lines 20` keeps files with a function that long. `src/medium.rs` has 17
    // lines and no long function.
    let files_lines_only = render_json(
        &report,
        RenderOptions::new(ViewMode::Files, OutputFormat::Json, MetricKind::Lines, None)
            .with_filters(MetricFilters::new().with_min_lines(20)),
    );
    let rows_lines = files_lines_only["files"].as_array().expect("files");
    assert_eq!(rows_lines.len(), 1);
    assert_eq!(rows_lines[0]["path"], "src/long_simple.rs");

    // `--by file --min-cognitive 4` keeps files containing at least one matching function (`src/medium.rs`).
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
