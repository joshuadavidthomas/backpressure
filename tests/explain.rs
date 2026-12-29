use std::process::Command;
use std::sync::LazyLock;

use backpressure::error::Error;
use backpressure::error::InvalidExplainTargetReason;
use backpressure::explain::Contributor;
use backpressure::explain::ContributorKind;
use backpressure::explain::ExplainOptions;
use backpressure::explain::ExplainTarget;
use backpressure::explain::FileExplanation;
use backpressure::explain::FunctionExplanation;
use backpressure::explain::explain_bytes_for_target;
use backpressure::explain::explain_source;
use backpressure::explain::explain_target;
use backpressure::lang::LanguageDefinition;
use backpressure::lang::LanguageOrigin;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::lang::LanguageSpec;
use backpressure::metrics::MetricKind;
use backpressure::metrics::analyze_source;
use backpressure::pack::PACKS_DIR_ENV;
use backpressure::render;
use backpressure::render::ColorPreference;
use backpressure::render::OutputFormat;
use backpressure::render::RenderOptions;
use backpressure::render::ViewMode;
use camino::Utf8Path;
use camino::Utf8PathBuf;

#[path = "support/registry.rs"]
mod support;

static CORE_PACKS: LazyLock<Result<LanguageRegistry, Error>> =
    LazyLock::new(|| support::pack_registry(&["rust", "python", "typescript", "go"]));

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn registry() -> &'static LanguageRegistry {
    CORE_PACKS
        .as_ref()
        .expect("core language packs should install and load")
}

static BRACELESS_PACKS: LazyLock<Result<LanguageRegistry, Error>> =
    LazyLock::new(|| support::pack_registry(&["r", "java", "zig"]));

/// `(line, kind, label, cognitive, cyclomatic)` for each contributor, in order.
fn contributor_rows(func: &FunctionExplanation) -> Vec<(usize, ContributorKind, &str, u64, u64)> {
    func.contributors()
        .iter()
        .map(|c| (c.line(), c.kind(), c.label(), c.cognitive(), c.cyclomatic()))
        .collect()
}

static RUBY_PACK: LazyLock<Result<LanguageRegistry, Error>> =
    LazyLock::new(|| support::pack_registry(&["ruby"]));

static BLOOD_PACK: LazyLock<Result<LanguageRegistry, Error>> =
    LazyLock::new(|| support::pack_registry(&["blood"]));

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn explain_braceless(path: &str, slug: &str, source: &str) -> FileExplanation {
    let registry = BRACELESS_PACKS
        .as_ref()
        .expect("r, java, and zig packs should install and load");
    explain_in(registry, path, slug, source)
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn explain_ruby(source: &str) -> FileExplanation {
    let registry = RUBY_PACK
        .as_ref()
        .expect("ruby pack should install and load");
    explain_in(registry, "s.rb", "ruby", source)
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn explain_in(
    registry: &LanguageRegistry,
    path: &str,
    slug: &str,
    source: &str,
) -> FileExplanation {
    let spec = registry
        .get(&LanguageSlug::new(slug))
        .expect("pack language should exist");
    let explained = explain_source(Utf8Path::new(path), spec, source).expect("sample should parse");
    let analyzed = analyze_source(Utf8Path::new(path), spec, source).expect("sample should parse");
    for (func_exp, func_met) in explained.functions().iter().zip(analyzed.functions()) {
        assert_eq!(func_exp.metrics().metrics(), func_met.metrics());
        assert_invariants(func_exp);
    }
    explained
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn explain_sample(path: &str, slug: &str, source: &str) -> FileExplanation {
    let spec = registry()
        .get(&LanguageSlug::new(slug))
        .expect("pack language should exist");
    let explained = explain_source(Utf8Path::new(path), spec, source).expect("sample should parse");
    let analyzed = analyze_source(Utf8Path::new(path), spec, source).expect("sample should parse");

    assert_eq!(
        explained.functions().len(),
        analyzed.functions().len(),
        "{path}: explained function count must match analyze_source"
    );

    for (func_exp, func_met) in explained.functions().iter().zip(analyzed.functions()) {
        assert_eq!(func_exp.metrics().name(), func_met.name());
        assert_eq!(func_exp.metrics().line(), func_met.line());
        assert_eq!(func_exp.metrics().end_line(), func_met.end_line());
        assert_eq!(func_exp.metrics().metrics(), func_met.metrics());
        assert_invariants(func_exp);
    }

    explained
}

fn assert_invariants(func: &FunctionExplanation) {
    let metrics = func.metrics();
    let contributors = func.contributors();

    let cog_sum: u64 = contributors.iter().map(Contributor::cognitive).sum();
    assert_eq!(
        cog_sum,
        metrics.metrics().cognitive(),
        "{}: sum(contributor.cognitive) must equal metrics.cognitive()",
        metrics.name()
    );

    let cyc_sum: u64 = contributors.iter().map(Contributor::cyclomatic).sum();
    assert_eq!(
        1 + cyc_sum,
        metrics.metrics().cyclomatic(),
        "{}: 1 + sum(contributor.cyclomatic) must equal metrics.cyclomatic()",
        metrics.name()
    );

    let max_depth = contributors
        .iter()
        .map(Contributor::depth)
        .max()
        .unwrap_or(0);
    assert_eq!(
        max_depth,
        metrics.metrics().nesting(),
        "{}: max(contributor.depth) must equal metrics.nesting()",
        metrics.name()
    );

    let exit_count = u64::try_from(
        contributors
            .iter()
            .filter(|c| c.kind() == ContributorKind::Exit)
            .count(),
    )
    .unwrap_or(u64::MAX);
    assert_eq!(
        exit_count,
        func.explicit_exits(),
        "{}: Exit contributor count must equal explicit_exits",
        metrics.name()
    );

    if exit_count == 0 {
        assert_eq!(
            metrics.metrics().exits(),
            1,
            "{}: function with 0 explicit exits must report exits == 1",
            metrics.name()
        );
    } else {
        assert!(
            metrics.metrics().exits() == exit_count || metrics.metrics().exits() == exit_count + 1,
            "{}: exits ({}) must equal explicit_exits ({exit_count}) or explicit_exits + 1",
            metrics.name(),
            metrics.metrics().exits()
        );
    }
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn render_to_string(
    explanation: &FileExplanation,
    format: OutputFormat,
    sort: MetricKind,
    top: Option<usize>,
) -> String {
    let mut out = Vec::new();
    render::explain(
        explanation,
        RenderOptions::new(ViewMode::Functions, format, sort, top)
            .with_color(ColorPreference::Never),
        &mut out,
    )
    .expect("render_explain should succeed");
    String::from_utf8(out).expect("rendered output should be valid UTF-8")
}

#[test]
fn invariants_hold_across_rust_constructs() {
    let source = r"
fn linear(x: i32) -> i32 {
    x + 1
}

fn cost_bad(paid: bool, in_stock: bool, express: bool) -> i32 {
    if paid {
        if in_stock {
            if express {
                return 20;
            } else {
                return 5;
            }
        } else {
            return 0;
        }
    } else {
        return 0;
    }
}

fn complex_rust(items: &[i32], a: bool, b: bool, c: bool) -> i32 {
    'outer: for &item in items {
        if a && b && c || item > 10 {
            continue 'outer;
        } else if item < 0 {
            match item {
                -1 => return -1,
                -2 => break 'outer,
                _ => {}
            }
        }
    }
    let mapped: i32 = items
        .iter()
        .map(|&x| if x > 0 { x } else { 0 })
        .sum();
    let simple_closure = items.iter().any(|&x| x == 1 || x == 2);
    if simple_closure {
        return mapped;
    }
    return 0;
}
";

    let file = explain_sample("sample.rs", "rust", source);
    assert_eq!(file.functions().len(), 3);

    let linear = &file.functions()[0];
    assert_eq!(linear.metrics().name(), "linear");
    assert_eq!(linear.contributors(), []);
    assert_eq!(linear.metrics().metrics().cognitive(), 0);
    assert_eq!(linear.metrics().metrics().cyclomatic(), 1);
    assert_eq!(linear.metrics().metrics().nesting(), 0);
    assert_eq!(linear.metrics().metrics().exits(), 1);

    let bad = &file.functions()[1];
    assert_eq!(bad.metrics().name(), "cost_bad");
    assert_eq!(bad.metrics().metrics().cognitive(), 9);
    assert_eq!(bad.metrics().metrics().cyclomatic(), 4);
    assert_eq!(bad.metrics().metrics().nesting(), 3);
    assert_eq!(bad.explicit_exits(), 4);

    let complex = &file.functions()[2];
    assert_eq!(complex.metrics().name(), "complex_rust");
    assert_eq!(complex.explicit_exits(), 3);
    assert_eq!(
        complex.metrics().metrics().exits(),
        complex.explicit_exits().max(1)
    );
    assert!(
        complex
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::LogicalSwitch)
    );
    assert!(
        complex
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::LogicalContinuation && c.cognitive() == 0)
    );
    assert!(
        complex
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::LabeledJump && c.label() == "continue")
    );
    assert!(
        complex
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Lambda)
    );
    assert!(
        complex
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Switch && c.label() == "match")
    );
    assert!(
        complex
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::SwitchArm && c.cyclomatic() == 1)
    );
}

#[test]
fn invariants_hold_across_python_constructs() {
    let source = r"
def process(items, flag_a, flag_b):
    total = 0
    for item in items:
        if flag_a and flag_b or item > 10:
            total += 1
        elif item < 0:
            try:
                total += 100 // item
            except ZeroDivisionError:
                raise ValueError('zero')
        else:
            total += item if item > 2 else 0
    else:
        total += 1

    match total:
        case 0:
            return -1
        case 1:
            return 1
        case _:
            return total

def only_lambda_logic(items):
    return any(map(lambda x: x == 1 or x == 2, items))
";

    let file = explain_sample("sample.py", "python", source);
    assert_eq!(file.functions().len(), 2);

    let process = &file.functions()[0];
    assert_eq!(process.metrics().name(), "process");
    assert_eq!(process.explicit_exits(), 4);
    assert!(
        process
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Catch && c.label() == "except")
    );
    assert!(
        process
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::ElseIf && c.label() == "elif")
    );
    assert!(
        process
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::LogicalSwitch
                && (c.label() == "and" || c.label() == "or"))
    );
    assert!(
        process
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Exit && c.label() == "raise")
    );

    let lambda_fn = &file.functions()[1];
    assert_eq!(lambda_fn.metrics().metrics().nesting(), 0);
    assert_eq!(lambda_fn.explicit_exits(), 1);
    assert_eq!(lambda_fn.metrics().metrics().exits(), 1);
}

#[test]
fn logical_sequence_ends_at_an_intervening_call() {
    // The `.get("b")` call separates two `or` sequences, so each one scores +1.
    let source = "def lookup(x):\n    return (x.get(\"a\") or {}).get(\"b\") or {}\n";

    let file = explain_sample("lookup.py", "python", source);
    let lookup = &file.functions()[0];
    assert_eq!(lookup.metrics().metrics().cognitive(), 2);

    let kinds: Vec<ContributorKind> = lookup
        .contributors()
        .iter()
        .map(Contributor::kind)
        .filter(|kind| *kind != ContributorKind::Exit)
        .collect();
    assert_eq!(
        kinds,
        [
            ContributorKind::LogicalSwitch,
            ContributorKind::LogicalSwitch
        ]
    );
}

#[test]
fn invariants_hold_across_typescript_constructs() {
    let source = r"
function route(items: number[], a: boolean, b: boolean): number {
    let acc = 0;
    for (const item of items) {
        if (a && b) {
            try {
                acc += item > 5 ? item : 0;
            } catch (err) {
                throw err;
            }
        } else if (item < 0) {
            switch (item) {
                case -1:
                    return -1;
                case -2:
                    acc -= 2;
                    break;
                default:
                    acc -= 1;
            }
        }
    }
    return acc;
}
";

    let file = explain_sample("sample.ts", "typescript", source);
    assert_eq!(file.functions().len(), 1);

    let route = &file.functions()[0];
    assert_eq!(route.explicit_exits(), 3);
    assert_eq!(
        route.metrics().metrics().exits(),
        route.explicit_exits().max(1)
    );
    assert!(
        route
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Ternary && c.label() == "?:")
    );
    assert!(
        route
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Catch && c.label() == "catch")
    );
    assert!(
        route
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Exit && c.label() == "throw")
    );
}

#[test]
fn invariants_hold_across_go_constructs() {
    let source = r"
package sample

func dispatch(items []int, a bool, b bool) int {
    sum := 0
outer:
    for _, item := range items {
        if a && b || item > 10 {
            continue outer
        } else if item < 0 {
            switch item {
            case -1:
                return -1
            case -2:
                sum += 2
            default:
                sum += 1
            }
        } else {
            sum += item
        }
    }
    return sum
}
";

    let file = explain_sample("sample.go", "go", source);
    assert_eq!(file.functions().len(), 1);

    let dispatch = &file.functions()[0];
    assert_eq!(dispatch.explicit_exits(), 2);
    assert_eq!(
        dispatch.metrics().metrics().exits(),
        dispatch.explicit_exits().max(1)
    );
    assert!(
        dispatch
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Else && c.label() == "else")
    );
    assert!(
        dispatch
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::ElseIf && c.label() == "else if")
    );
    assert!(
        dispatch
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Switch && c.label() == "switch")
    );
    assert!(
        dispatch
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::LabeledJump && c.label() == "continue")
    );
}

#[test]
fn invariants_hold_across_benchmark_fixtures_four_languages() {
    let root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("benches")
        .join("fixtures")
        .join("tree");

    let fixture_files = [
        ("rust", "rust/diff.rs"),
        ("rust", "rust/report.rs"),
        ("rust", "rust/walk.rs"),
        ("python", "python/requests/models.py"),
        ("python", "python/requests/sessions.py"),
        ("typescript", "typescript/hono/context.ts"),
        ("typescript", "typescript/hono/hono-base.ts"),
        ("typescript", "typescript/hono/request.ts"),
        ("typescript", "typescript/hono/trie-router-node.ts"),
        ("go", "go/cobra/args.go"),
        ("go", "go/cobra/command.go"),
    ];

    let mut total_functions = 0usize;
    for (slug, rel) in fixture_files {
        let full_path = root.join(rel);
        let source = std::fs::read_to_string(&full_path).expect("fixture should exist");
        let explained = explain_sample(rel, slug, &source);
        total_functions += explained.functions().len();
    }

    assert!(
        total_functions > 250,
        "expected to verify hundreds of real-world functions, got {total_functions}"
    );
}

#[test]
fn line_targeting_picks_innermost_function_and_handles_closures() {
    let source = r"fn outer(items: &[i32]) -> i32 {
    fn inner(x: i32) -> i32 {
        if x > 0 {
            return x;
        }
        0
    }

    let total: i32 = items
        .iter()
        .map(|&v| {
            if v > 1 {
                inner(v)
            } else {
                0
            }
        })
        .sum();
    total
}
";
    let spec = registry()
        .get(&LanguageSlug::new("rust"))
        .expect("rust pack");

    // Line 4 is inside nested `fn inner` (lines 2..7).
    let inner_target = ExplainTarget::parse("nested.rs:4").expect("valid target");
    let inner_exp =
        explain_bytes_for_target(&inner_target, spec, source.as_bytes(), &[]).expect("inner");
    assert_eq!(inner_exp.functions().len(), 1);
    assert_eq!(inner_exp.functions()[0].metrics().name(), "inner");
    assert_invariants(&inner_exp.functions()[0]);

    // Line 12 is inside the closure in `outer`, so `outer` is the innermost named function.
    let outer_target = ExplainTarget::parse("nested.rs:12").expect("valid target");
    let outer_exp =
        explain_bytes_for_target(&outer_target, spec, source.as_bytes(), &[]).expect("outer");
    assert_eq!(outer_exp.functions().len(), 1);
    assert_eq!(outer_exp.functions()[0].metrics().name(), "outer");
    assert!(
        outer_exp.functions()[0]
            .contributors()
            .iter()
            .any(|c| c.kind() == ContributorKind::Lambda)
    );
    assert_invariants(&outer_exp.functions()[0]);

    // Line 20 is the closing brace of `outer`, still covered by `outer`.
    let end_target = ExplainTarget::parse("nested.rs:20").expect("valid target");
    let end_exp = explain_bytes_for_target(&end_target, spec, source.as_bytes(), &[]).expect("end");
    assert_eq!(end_exp.functions()[0].metrics().name(), "outer");

    // Line 25 is past the end of the file -> NoFunctionAtLine.
    let missing_target = ExplainTarget::parse("nested.rs:25").expect("valid target");
    let err = explain_bytes_for_target(&missing_target, spec, source.as_bytes(), &[])
        .expect_err("line outside any function should fail");
    assert!(matches!(err, Error::NoFunctionAtLine { line: 25, .. }));
}

#[test]
fn function_name_filter_and_errors() {
    let source = r"
fn alpha(x: bool) -> i32 {
    if x { 1 } else { 0 }
}

fn beta(x: bool, y: bool) -> i32 {
    if x {
        if y { 2 } else { 1 }
    } else {
        0
    }
}
";
    let spec = registry()
        .get(&LanguageSlug::new("rust"))
        .expect("rust pack");
    let target = ExplainTarget::parse("filter.rs").expect("valid target");

    let one = explain_bytes_for_target(&target, spec, source.as_bytes(), &[String::from("alpha")])
        .expect("alpha should match");
    assert_eq!(one.functions().len(), 1);
    assert_eq!(one.functions()[0].metrics().name(), "alpha");

    let both = explain_bytes_for_target(
        &target,
        spec,
        source.as_bytes(),
        &[String::from("alpha"), String::from("beta")],
    )
    .expect("both should match");
    assert_eq!(both.functions().len(), 2);

    let err =
        explain_bytes_for_target(&target, spec, source.as_bytes(), &[String::from("missing")])
            .expect_err("missing function name should error");
    assert!(matches!(err, Error::FunctionNotFound { .. }));
}

#[test]
fn target_parsing_and_error_variants() {
    assert_eq!(
        ExplainTarget::parse("src/metrics.rs").expect("file target"),
        ExplainTarget::File {
            path: Utf8PathBuf::from("src/metrics.rs"),
        }
    );
    assert_eq!(
        ExplainTarget::parse("src/metrics.rs:42").expect("line target"),
        ExplainTarget::Line {
            path: Utf8PathBuf::from("src/metrics.rs"),
            line: 42,
        }
    );
    assert_eq!(
        ExplainTarget::parse(r"C:\repo\main.rs:12").expect("windows line target"),
        ExplainTarget::Line {
            path: Utf8PathBuf::from(r"C:\repo\main.rs"),
            line: 12,
        }
    );
    assert_eq!(
        ExplainTarget::parse(r"C:\repo\main.rs").expect("windows file target"),
        ExplainTarget::File {
            path: Utf8PathBuf::from(r"C:\repo\main.rs"),
        }
    );

    assert!(matches!(
        ExplainTarget::parse(""),
        Err(Error::InvalidExplainTarget {
            reason: InvalidExplainTargetReason::Empty,
            ..
        })
    ));
    assert!(matches!(
        ExplainTarget::parse("foo.rs:0"),
        Err(Error::InvalidExplainTarget {
            reason: InvalidExplainTargetReason::ZeroLineNumber,
            ..
        })
    ));
    assert!(matches!(
        ExplainTarget::parse("foo.rs:"),
        Err(Error::InvalidExplainTarget {
            reason: InvalidExplainTargetReason::MissingLineNumber,
            ..
        })
    ));
    assert!(matches!(
        ExplainTarget::parse("foo.rs:999999999999999999999999999999"),
        Err(Error::InvalidExplainTarget {
            reason: InvalidExplainTargetReason::InvalidLineNumber,
            ..
        })
    ));

    let dir = tempfile::tempdir().expect("tempdir");
    let unknown_ext = Utf8PathBuf::from_path_buf(dir.path().join("notes.txt")).expect("utf8");
    std::fs::write(&unknown_ext, "hello").expect("write txt");

    let target = ExplainTarget::File { path: unknown_ext };
    let err = explain_target(&target, registry(), &ExplainOptions::new())
        .expect_err("unknown extension should error");
    assert!(matches!(
        err,
        Error::UnsupportedExplainFile {
            pack_hint: None,
            ..
        }
    ));

    // Explicit unknown `--lang` returns UnknownLanguage.
    let err = explain_target(
        &target,
        registry(),
        &ExplainOptions::new().with_language(Some(String::from("nonexistent"))),
    )
    .expect_err("unknown --lang should error");
    assert!(matches!(err, Error::UnknownLanguage { .. }));

    // Extensionless file works when `--lang rust` is provided.
    let no_ext = Utf8PathBuf::from_path_buf(dir.path().join("script")).expect("utf8");
    std::fs::write(&no_ext, "fn ok(a: bool) { if a {} }\n").expect("write script");
    let exp = explain_target(
        &ExplainTarget::File { path: no_ext },
        registry(),
        &ExplainOptions::new().with_language(Some(String::from("rust"))),
    )
    .expect("--lang override should succeed");
    assert_eq!(exp.functions().len(), 1);
    assert_eq!(exp.functions()[0].metrics().name(), "ok");
}

#[test]
fn text_and_json_rendering_cover_nesting_peak_snippets_and_sorting() {
    let long_condition = "a".repeat(120);
    let source = format!(
        "fn flat() -> i32 {{\n    1\n}}\n\nfn deep(flag: bool) -> i32 {{\n    if flag {{\n        if {long_condition}.len() > 0 {{\n            return 1;\n        }}\n    }}\n    return 0;\n}}\n"
    );
    let explained = explain_sample("render.rs", "rust", &source);

    let text = render_to_string(&explained, OutputFormat::Text, MetricKind::Cognitive, None);
    // `deep` should sort ahead of `flat` by cognitive complexity.
    let deep_pos = text.find("deep  render.rs:5-12").expect("deep header");
    let flat_pos = text.find("flat  render.rs:1-3").expect("flat header");
    assert!(deep_pos < flat_pos, "expected deep before flat:\n{text}");
    assert!(text.contains("cog 3 · cyc 3 · nest 2 · npath 3 · exits 2 · lines 8"));
    assert!(text.contains("+2 (1+1)"));
    assert!(text.contains("2 (peak)"));
    assert!(
        text.contains("..."),
        "long snippet should truncate:\n{text}"
    );
    assert!(text.contains("(no control-flow contributors)"));

    let top_one = render_to_string(
        &explained,
        OutputFormat::Text,
        MetricKind::Cognitive,
        Some(1),
    );
    assert!(top_one.contains("deep"));
    assert!(!top_one.contains("flat  render.rs"));

    let json_text = render_to_string(
        &explained,
        OutputFormat::Json,
        MetricKind::Cognitive,
        Some(1),
    );
    let value: serde_json::Value = serde_json::from_str(&json_text).expect("valid json");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["path"], "render.rs");
    assert_eq!(value["language"], "rust");
    assert_eq!(value["language_display"], "Rust");
    let funcs = value["functions"].as_array().expect("functions array");
    assert_eq!(funcs.len(), 1);
    assert_eq!(funcs[0]["name"], "deep");
    assert_eq!(funcs[0]["cognitive"], 3);
    assert_eq!(funcs[0]["cyclomatic"], 3);
    assert_eq!(funcs[0]["nesting"], 2);
    assert_eq!(funcs[0]["explicit_exits"], 2);
    assert_eq!(
        funcs[0]["contributors"].as_array().expect("contribs").len(),
        4
    );
}

#[test]
fn cli_explain_end_to_end() {
    // Ensure core packs are installed in test_packs_root().
    let _ = registry();
    let packs_root = support::test_packs_root();
    let dir = tempfile::tempdir().expect("tempdir");
    let sample_path = dir.path().join("demo.rs");
    std::fs::write(
        &sample_path,
        r"fn alpha() -> i32 { 1 }

fn beta(a: bool, b: bool) -> i32 {
    if a {
        if b {
            return 1;
        }
    }
    return 0;
}
",
    )
    .expect("write demo.rs");

    let bin = env!("CARGO_BIN_EXE_bp");
    let line_target = format!("{}:5", sample_path.display());
    let output = Command::new(bin)
        .env(PACKS_DIR_ENV, packs_root.as_str())
        .args(["explain", &line_target, "--json", "--color", "never"])
        .output()
        .expect("bp explain should run");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout should be json");
    assert_eq!(json["functions"].as_array().expect("arr").len(), 1);
    assert_eq!(json["functions"][0]["name"], "beta");
    assert_eq!(json["functions"][0]["cognitive"], 3);

    // `--function alpha` selects only alpha.
    let fn_output = Command::new(bin)
        .env(PACKS_DIR_ENV, packs_root.as_str())
        .args([
            "explain",
            &sample_path.display().to_string(),
            "--function",
            "alpha",
            "--color",
            "never",
        ])
        .output()
        .expect("bp explain --function should run");
    assert!(fn_output.status.success());
    let stdout = String::from_utf8(fn_output.stdout).expect("utf8");
    assert!(stdout.contains("alpha"));
    assert!(!stdout.contains("beta"));

    // Invalid line target returns non-zero exit code with helpful stderr.
    let bad_target = format!("{}:99", sample_path.display());
    let err_output = Command::new(bin)
        .env(PACKS_DIR_ENV, packs_root.as_str())
        .args(["explain", &bad_target])
        .output()
        .expect("bp explain should run");
    assert!(!err_output.status.success());
    let stderr = String::from_utf8_lossy(&err_output.stderr);
    assert!(
        stderr.contains("no function spans line 99"),
        "stderr: {stderr}"
    );
}

#[test]
fn ruby_block_return_is_attributed_to_the_method_and_lambda_return_is_not() {
    use ContributorKind::Block;
    use ContributorKind::Branch;
    use ContributorKind::Exit;
    use ContributorKind::Lambda;

    let file = explain_ruby(
        "def first(items)\n  items.each do |x|\n    return x if x > 0\n  end\n  nil\nend\n\n\
         def make(ok)\n  lambda { return 1 if ok }\nend\n",
    );
    let [block_fn, lambda_fn] = file.functions() else {
        panic!("expected two functions, got {}", file.functions().len());
    };
    assert_eq!(
        contributor_rows(block_fn),
        [
            (2, Block, "block", 0, 0),
            (3, Branch, "if", 2, 1),
            (3, Exit, "return", 0, 0),
        ]
    );
    assert_eq!(block_fn.explicit_exits(), 1);
    assert_eq!(block_fn.metrics().metrics().exits(), 2);

    assert_eq!(
        contributor_rows(lambda_fn),
        [(9, Lambda, "closure", 0, 0), (9, Branch, "if", 2, 1)]
    );
    assert_eq!(lambda_fn.explicit_exits(), 0);
    assert_eq!(lambda_fn.metrics().metrics().exits(), 1);
}

#[test]
fn braceless_else_return_attributes_both_else_and_exit() {
    use ContributorKind::Branch;
    use ContributorKind::Else;
    use ContributorKind::Exit;

    let r = explain_braceless(
        "sign.R",
        "r",
        "sign <- function(x) {\n    if (x > 0) return(1) else return(-1)\n}\n",
    );
    assert_eq!(
        contributor_rows(&r.functions()[0]),
        [
            (2, Branch, "if", 1, 1),
            (2, Exit, "return", 0, 0),
            (2, Else, "else", 1, 0),
            (2, Exit, "return", 0, 0),
        ]
    );

    let java = explain_braceless(
        "A.java",
        "java",
        "class A {\n    int f(int x) {\n        if (x > 0) foo(); else return 1;\n        return 0;\n    }\n}\n",
    );
    assert_eq!(
        contributor_rows(&java.functions()[0]),
        [
            (3, Branch, "if", 1, 1),
            (3, Else, "else", 1, 0),
            (3, Exit, "return", 0, 0),
            (4, Exit, "return", 0, 0),
        ]
    );

    let zig = explain_braceless(
        "f.zig",
        "zig",
        "fn f(x: ?u8) u8 {\n    const v = if (x) |v| v else return 0;\n    return v;\n}\n",
    );
    assert_eq!(
        contributor_rows(&zig.functions()[0]),
        [
            (2, Branch, "if", 1, 1),
            (2, Else, "else", 1, 0),
            (2, Exit, "return", 0, 0),
            (3, Exit, "return", 0, 0),
        ]
    );
}

#[test]
fn zig_catch_handler_attributes_catch_and_its_construct() {
    use ContributorKind::Branch;
    use ContributorKind::Catch;
    use ContributorKind::Else;
    use ContributorKind::Exit;

    let source = "fn ret() !u32 {\n    return foo() catch return 2;\n}\n\nfn cond(ok: bool) u32 {\n    return foo() catch if (ok) 1 else 2;\n}\n";
    let zig = explain_braceless("c.zig", "zig", source);
    let [ret, cond] = zig.functions() else {
        panic!("expected two functions");
    };
    assert_eq!(
        contributor_rows(ret),
        [
            (2, Exit, "return", 0, 0),
            (2, Catch, "catch", 1, 1),
            (2, Exit, "return", 0, 0),
        ]
    );
    assert_eq!(ret.explicit_exits(), 2);
    assert_eq!(
        contributor_rows(cond),
        [
            (6, Exit, "return", 0, 0),
            (6, Catch, "catch", 1, 1),
            (6, Branch, "if", 2, 1),
            (6, Else, "else", 1, 0),
        ]
    );
}

static LABEL_PACKS: LazyLock<Result<LanguageRegistry, Error>> = LazyLock::new(|| {
    support::pack_registry(&[
        "powershell",
        "bash",
        "php",
        "gdshader",
        "wgsl",
        "hlsl",
        "dart",
        "odin",
        "python",
        "starlark",
        "luau",
        "lua",
        "rust",
        "typescript",
        "elixir",
        "go",
        "zig",
        "ruby",
        "julia",
        "swift",
        "kotlin",
    ])
});

/// `(kind, label)` for every contributor in every function of `source`.
#[expect(clippy::expect_used, reason = "Integration test helper")]
fn labels(path: &str, slug: &str, source: &str) -> Vec<(ContributorKind, String)> {
    let registry = LABEL_PACKS
        .as_ref()
        .expect("label packs should install and load");
    let spec = registry
        .get(&LanguageSlug::new(slug))
        .expect("pack language should exist");
    let file = explain_source(Utf8Path::new(path), spec, source).expect("sample should parse");
    file.functions()
        .iter()
        .flat_map(FunctionExplanation::contributors)
        .map(|c| (c.kind(), c.label().to_owned()))
        .collect()
}

fn labels_of(rows: &[(ContributorKind, String)], kind: ContributorKind) -> Vec<&str> {
    rows.iter()
        .filter(|(k, _)| *k == kind)
        .map(|(_, label)| label.as_str())
        .collect()
}

#[test]
fn exit_labels_keep_source_keywords() {
    let cases: &[(&str, &str, &str, &[&str])] = &[
        (
            "a.ps1",
            "powershell",
            "function f($x) {\n  if ($x) { return 1 }\n  if ($x -gt 2) { throw 'no' }\n  exit 3\n}\n",
            &["return", "throw", "exit"],
        ),
        (
            "a.sh",
            "bash",
            "f() {\n  if [ -z \"$1\" ]; then\n    return 1\n  fi\n  exit 2\n}\n",
            &["return", "exit"],
        ),
        (
            "a.php",
            "php",
            "<?php\nfunction f($x) {\n  if ($x) { exit(1); }\n  return 2;\n}\n",
            &["exit", "return"],
        ),
        (
            "a.gdshader",
            "gdshader",
            "shader_type spatial;\nvoid fragment() {\n  if (ALPHA < 0.5) { discard; }\n}\n",
            &["discard"],
        ),
        (
            "a.wgsl",
            "wgsl",
            "fn f(x: f32) -> f32 {\n  if (x < 0.0) { discard; }\n  return x;\n}\n",
            &["discard", "return"],
        ),
        (
            "a.hlsl",
            "hlsl",
            "float f(float x) {\n  if (x < 0) { discard; }\n  return x;\n}\n",
            &["discard", "return"],
        ),
        (
            "a.dart",
            "dart",
            "int f(int x) {\n  try {\n    return x;\n  } catch (e) {\n    rethrow;\n  }\n}\n",
            &["return", "rethrow"],
        ),
        (
            "a.odin",
            "odin",
            "package a\n\nf :: proc() -> (int, bool) {\n\tx := g() or_return\n\treturn x, true\n}\n",
            &["return"],
        ),
    ];
    for &(path, slug, source, expected) in cases {
        let rows = labels(path, slug, source);
        assert_eq!(labels_of(&rows, ContributorKind::Exit), expected, "{path}");
    }
}

#[test]
fn abort_builtin_exit_labels_keep_source_names() {
    let cases: &[(&str, &str, &str, &[&str])] = &[
        (
            "a.rs",
            "rust",
            "fn f(x: u8) {\n    match x {\n        0 => panic!(\"zero\"),\n        1 => unreachable!(),\n        2 => todo!(),\n        _ => unimplemented!(),\n    }\n}\n",
            &["panic", "unreachable", "todo", "unimplemented"],
        ),
        (
            "a.go",
            "go",
            "package a\n\nfunc f() {\n\tpanic(\"no\")\n}\n",
            &["panic"],
        ),
        (
            "a.zig",
            "zig",
            "fn f(x: ?u8) u8 {\n    if (x == null) @panic(\"no\");\n    const y = x orelse unreachable;\n    unreachable;\n}\n",
            &["panic", "unreachable", "unreachable"],
        ),
        (
            "a.rb",
            "ruby",
            "def f(x)\n  raise ArgumentError if x\n  fail\nend\n",
            &["raise", "fail"],
        ),
        (
            "a.jl",
            "julia",
            "function f(x)\n    error(\"no\")\nend\n",
            &["error"],
        ),
        (
            "a.ex",
            "elixir",
            "defmodule A do\n  def f(x) do\n    exit(:no)\n  end\nend\n",
            &["exit"],
        ),
        (
            "a2.php",
            "php",
            "<?php\nfunction f() {\n  die(\"no\");\n}\n",
            &["die"],
        ),
        (
            "a.swift",
            "swift",
            "func f() {\n    fatalError(\"no\")\n    preconditionFailure(\"no\")\n}\n",
            &["fatalError", "preconditionFailure"],
        ),
        (
            "a.kt",
            "kotlin",
            "fun f() {\n    error(\"no\")\n    TODO(\"later\")\n}\n",
            &["error", "TODO"],
        ),
    ];
    for &(path, slug, source, expected) in cases {
        let rows = labels(path, slug, source);
        assert_eq!(labels_of(&rows, ContributorKind::Exit), expected, "{path}");
    }
}

#[test]
fn r_stop_exit_keeps_its_name() {
    let source = "f <- function(x) {\n  if (x) stop(\"bad\")\n  return(x)\n}\n";
    let file = explain_braceless("a.R", "r", source);
    let exits: Vec<&str> = file.functions()[0]
        .contributors()
        .iter()
        .filter(|c| c.kind() == ContributorKind::Exit)
        .map(Contributor::label)
        .collect();
    assert_eq!(exits, ["stop", "return"]);
}

#[test]
fn unknown_exit_falls_back_to_exit() {
    let registry = LABEL_PACKS
        .as_ref()
        .expect("label packs should install and load");
    let python = registry
        .get(&LanguageSlug::new("python"))
        .expect("python pack should exist");
    let grammar = python
        .compiled()
        .expect("python should compile")
        .grammar()
        .clone();
    let query = format!(
        "{}\n(pass_statement) @exit\n",
        std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/langs/python/python.scm"
        ))
        .expect("python query should be readable")
    );
    let spec = LanguageSpec::from_definition(LanguageDefinition::new(
        LanguageSlug::new("pyexit"),
        String::from("PyExit"),
        LanguageOrigin::Config,
        grammar,
        query,
    ))
    .expect("custom query should compile");
    let file = explain_source(Utf8Path::new("a.py"), &spec, "def f():\n    pass\n")
        .expect("sample should parse");
    let exits: Vec<&str> = file.functions()[0]
        .contributors()
        .iter()
        .filter(|c| c.kind() == ContributorKind::Exit)
        .map(Contributor::label)
        .collect();
    assert_eq!(exits, ["exit"]);
}

#[test]
fn conditional_expressions_label_their_keyword() {
    let python = labels("a.py", "python", "def f(x):\n    return 1 if x else 2\n");
    assert_eq!(labels_of(&python, ContributorKind::Ternary), ["if"]);
    let starlark = labels("a.bzl", "starlark", "def f(x):\n    return 1 if x else 2\n");
    assert_eq!(labels_of(&starlark, ContributorKind::Ternary), ["if"]);
    let ts = labels(
        "a.ts",
        "typescript",
        "function f(x: boolean) {\n  return x ? 1 : 2;\n}\n",
    );
    assert_eq!(labels_of(&ts, ContributorKind::Ternary), ["?:"]);
    let elixir = labels(
        "a.ex",
        "elixir",
        "defmodule A do\n  def f(x) do\n    with {:ok, y} <- x do\n      y\n    end\n  end\nend\n",
    );
    assert_eq!(labels_of(&elixir, ContributorKind::Branch), ["with"]);
}

#[test]
fn logical_labels_read_the_operator_token() {
    // Contributors on one line keep walk order, so compare the sorted operators.
    let logical = |rows: &[(ContributorKind, String)]| -> Vec<String> {
        let mut labels = rows
            .iter()
            .filter(|(k, _)| {
                matches!(
                    k,
                    ContributorKind::LogicalSwitch | ContributorKind::LogicalContinuation
                )
            })
            .map(|(_, label)| label.clone())
            .collect::<Vec<_>>();
        labels.sort();
        labels
    };
    let luau_src = "local function f(a, b, c)\n  return a and b or c\nend\n";
    assert_eq!(logical(&labels("a.luau", "luau", luau_src)), ["and", "or"]);
    assert_eq!(logical(&labels("a.lua", "lua", luau_src)), ["and", "or"]);
    let rust = labels(
        "a.rs",
        "rust",
        "fn f(a: bool, b: bool, c: bool) -> bool {\n    a && b || c\n}\n",
    );
    assert_eq!(logical(&rust), ["&&", "||"]);
}

#[test]
fn lua_repeat_and_elseif_keep_source_keywords() {
    let source = "local function f(x)\n  repeat\n    x = x - 1\n  until x < 0\n  if x then\n    return 1\n  elseif x == 2 then\n    return 2\n  end\nend\n";
    for (path, slug) in [("a.lua", "lua"), ("a.luau", "luau")] {
        let rows = labels(path, slug, source);
        assert_eq!(
            labels_of(&rows, ContributorKind::Loop),
            ["repeat"],
            "{path}"
        );
        assert_eq!(
            labels_of(&rows, ContributorKind::ElseIf),
            ["elseif"],
            "{path}"
        );
    }
}

#[test]
fn blood_explain_attributes_nested_catch_closure_return_and_logical_filter() {
    let source = r"
fn demo(xs: Vec<u64>, a: bool, b: bool) -> Vec<u64> fails { ErrB } {
    let _ = try {
        risky()?
    } catch {
        ErrA {} => {
            if a { fail ErrB {} }
            0
        }
        _ => ?,
    }
    let _ = { x =>
        if x > 0 { return x }
        0
    }
    [x for x in xs if a && b]
}

fn multiline_comp(xs: Vec<u64>, guard: bool, b: bool) = [
    x: x
    for x in xs
    if
        guard
        && b
]

fn multiline_nested_if(xs: Vec<u64>, a: bool, b: bool, c: bool) = [
    x
    for x in xs
    if
        if a { b } else { c }
]
";
    let reg = BLOOD_PACK
        .as_ref()
        .expect("blood pack should install and load");
    let spec = reg
        .get(&LanguageSlug::new("blood"))
        .expect("blood pack should exist");
    let file = explain_source(Utf8Path::new("demo.blood"), spec, source)
        .expect("blood sample should parse");
    assert_eq!(file.functions().len(), 3);

    let demo = &file.functions()[0];
    assert_eq!(demo.metrics().metrics().exits(), 2);
    assert_eq!(
        contributor_rows(demo),
        [
            (6, ContributorKind::Catch, "catch", 1, 1),
            (7, ContributorKind::Branch, "if", 2, 1),
            (7, ContributorKind::Exit, "fail", 0, 0),
            (12, ContributorKind::Lambda, "closure", 0, 0),
            (13, ContributorKind::Branch, "if", 2, 1),
            (16, ContributorKind::Loop, "for", 1, 1),
            (16, ContributorKind::Branch, "if", 2, 1),
            (16, ContributorKind::LogicalSwitch, "&&", 1, 1),
        ],
    );

    let multiline = &file.functions()[1];
    assert_eq!(
        contributor_rows(multiline),
        [
            (21, ContributorKind::Loop, "for", 1, 1),
            (22, ContributorKind::Branch, "if", 2, 1),
            (24, ContributorKind::LogicalSwitch, "&&", 1, 1),
        ],
    );

    let nested_if = &file.functions()[2];
    assert_eq!(
        contributor_rows(nested_if),
        [
            (29, ContributorKind::Loop, "for", 1, 1),
            (30, ContributorKind::Branch, "if", 2, 1),
            (31, ContributorKind::Branch, "if", 3, 1),
            (31, ContributorKind::Else, "else", 1, 0),
        ],
    );
}

#[test]
fn rust_let_chain_wrapping_if_keeps_logical_label_and_sequence() {
    let source = r"
fn chain_if(a: Option<bool>, b: bool, c: bool) {
    if let Some(x) = a
        && b
        && if c { x } else { !x }
    {
        work();
    }
}
";
    let spec = registry()
        .get(&LanguageSlug::new("rust"))
        .expect("rust pack should exist");
    let file =
        explain_source(Utf8Path::new("chain.rs"), spec, source).expect("rust sample should parse");
    assert_eq!(file.functions().len(), 1);
    assert_eq!(
        contributor_rows(&file.functions()[0]),
        [
            (3, ContributorKind::Branch, "if", 1, 1),
            (4, ContributorKind::LogicalSwitch, "&&", 1, 1),
            (5, ContributorKind::LogicalContinuation, "&&", 0, 1),
            (5, ContributorKind::Branch, "if", 2, 1),
            (5, ContributorKind::Else, "else", 1, 0),
        ],
    );
}
