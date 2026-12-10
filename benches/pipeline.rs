use std::fmt::Write as _;

use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::metrics::MetricKind;
use backpressure::metrics::RepoReport;
use backpressure::metrics::TestInclusion;
use backpressure::metrics::analyze_bytes;
use backpressure::query::QueryIndex;
use backpressure::report::ColorPreference;
use backpressure::report::OutputFormat;
use backpressure::report::RenderOptions;
use backpressure::report::ViewMode;
use backpressure::report::render;
use camino::Utf8Path;
use divan::AllocProfiler;
use divan::Bencher;
use divan::black_box;
use divan::counter::BytesCount;
use tree_sitter::Parser;

#[path = "../tests/support/registry.rs"]
mod support;

#[global_allocator]
static ALLOC: AllocProfiler = AllocProfiler::system();

fn main() {
    divan::main();
}

const RUST_SAMPLE: &str = include_str!("fixtures/sample.rs");

const TS_SAMPLE: &str = r#"
export function routeRequest(req: Request, flags: Record<string, boolean>): number {
  if (!req.url) {
    return 400;
  }
  let score = 0;
  for (const key of Object.keys(flags)) {
    if (flags[key] && key.startsWith("x_")) {
      score += key.length > 4 ? 2 : 1;
    } else if (key === "admin" || key === "staff") {
      score += 10;
    }
  }
  switch (req.method) {
    case "GET":
      return score > 0 ? 200 : 204;
    case "POST":
      return score > 5 ? 201 : 403;
    default:
      return 405;
  }
}

export const transformItems = (items: number[]): number[] =>
  items.filter((x) => x > 0).map((x) => x * 2);
"#;

const PYTHON_SAMPLE: &str = r#"
def evaluate_order(order, inventory, rules):
    if not order or not order.items:
        return 0
    total = 0
    for item in order.items:
        if item.sku not in inventory:
            continue
        stock = inventory[item.sku]
        if stock.quantity < item.qty:
            if rules.allow_backorder and item.priority > 1:
                total += item.price * item.qty
            else:
                return -1
        elif item.express or stock.warehouse == "local":
            total += item.price * item.qty + 5
        else:
            total += item.price * item.qty
    return total
"#;

const GO_SAMPLE: &str = r"
package scheduler

func Schedule(jobs []int, limit int, strict bool) int {
	if len(jobs) == 0 || limit <= 0 {
		return 0
	}
	count := 0
	for _, job := range jobs {
		if job < 0 {
			if strict {
				return -1
			}
			continue
		} else if job > limit {
			count += limit
		} else {
			count += job
		}
	}
	return count
}
";

const SWIFT_SAMPLE: &str = r"
func evaluateScore(values: [Int], threshold: Int, bonus: Bool) -> Int {
    guard !values.isEmpty else {
        return 0
    }
    var total = 0
    for value in values {
        if value < 0 {
            continue
        } else if value > threshold && bonus {
            total += value * 2
        } else {
            total += value
        }
    }
    switch total {
    case 0:
        return 0
    case 1..<100:
        return total
    default:
        return 100
    }
}
";

// Load every grammar and query up front: CodSpeed measures a single call with no warmup, so a
// lazy load would otherwise land inside the measurement.
#[expect(clippy::expect_used, reason = "Benchmark setup helper")]
fn pack_registry() -> LanguageRegistry {
    let registry = support::pack_registry(&["rust", "typescript", "python", "go", "swift"])
        .expect("benchmark language packs");
    for spec in registry.iter() {
        spec.compiled().expect("load grammar");
    }
    registry
}

/// Baseline: Tree-sitter parsing alone on `src/metrics.rs`.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn stage_1_parse_only(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let compiled = spec.compiled().expect("compiled rust");
    let bytes = RUST_SAMPLE.as_bytes();
    let mut parser = Parser::new();
    parser
        .set_language(compiled.ts_language())
        .expect("set lang");

    bencher
        .counter(BytesCount::of_slice(bytes))
        .bench_local(move || {
            let tree = parser.parse(black_box(bytes), None).expect("parse");
            black_box(tree);
        });
}

/// Isolate `.scm` query execution and `QueryIndex` map construction on a pre-parsed tree.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn stage_2_query_index(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let compiled = spec.compiled().expect("compiled rust");
    let bytes = RUST_SAMPLE.as_bytes();
    let mut parser = Parser::new();
    parser
        .set_language(compiled.ts_language())
        .expect("set lang");
    let tree = parser.parse(bytes, None).expect("parse");

    bencher
        .counter(BytesCount::of_slice(bytes))
        .bench_local(move || {
            let index = QueryIndex::build(compiled, black_box(&tree), black_box(bytes));
            black_box(index);
        });
}

/// Full single-file pipeline (`Parser::parse` + `QueryIndex::build` + CST metrics) on `src/metrics.rs`.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn stage_3_analyze_rust_large(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let bytes = RUST_SAMPLE.as_bytes();
    let path = Utf8Path::new("src/metrics.rs");

    bencher
        .counter(BytesCount::of_slice(bytes))
        .bench_local(move || {
            let metrics = analyze_bytes(path, spec, black_box(bytes)).expect("analyze");
            black_box(metrics);
        });
}

/// Compare per-language analysis throughput across all built-in grammars.
#[divan::bench(args = ["rust", "typescript", "python", "go", "swift"])]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn analyze_by_language(bencher: Bencher<'_, '_>, lang: &str) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new(lang)).expect("pack lang");
    let (path, sample) = match lang {
        "typescript" => ("sample.ts", TS_SAMPLE),
        "python" => ("sample.py", PYTHON_SAMPLE),
        "go" => ("sample.go", GO_SAMPLE),
        "swift" => ("sample.swift", SWIFT_SAMPLE),
        _ => ("sample.rs", RUST_SAMPLE),
    };
    let repeated = if lang == "rust" {
        sample.to_owned()
    } else {
        sample.repeat(20)
    };
    let bytes = repeated.as_bytes();
    let path = Utf8Path::new(path);

    bencher
        .counter(BytesCount::of_slice(bytes))
        .bench_local(move || {
            let metrics = analyze_bytes(path, spec, black_box(bytes)).expect("analyze");
            black_box(metrics);
        });
}

/// Stress test `BigUint` `NPath` growth across chained conditionals (`2^N`).
#[divan::bench(args = [32, 128, 512])]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn npath_biguint_chain(bencher: Bencher<'_, '_>, branch_count: usize) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let mut source = String::from("fn chain(x: i32) -> i32 {\n    let mut n = 0;\n");
    for i in 0..branch_count {
        writeln!(source, "    if x == {i} {{ n += 1; }}").expect("write");
    }
    source.push_str("    n\n}\n");
    let bytes = source.as_bytes();
    let path = Utf8Path::new("chain.rs");

    bencher
        .counter(BytesCount::of_slice(bytes))
        .bench_local(move || {
            let metrics = analyze_bytes(path, spec, black_box(bytes)).expect("analyze");
            black_box(metrics);
        });
}

/// Benchmark `tabwriter` + `termcolor` + JSON formatting on a multi-file report.
#[divan::bench(args = ["overview", "functions_text", "functions_ansi", "functions_json"])]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn report_render(bencher: Bencher<'_, '_>, mode: &str) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let base = analyze_bytes(
        Utf8Path::new("src/metrics.rs"),
        spec,
        RUST_SAMPLE.as_bytes(),
    )
    .expect("analyze");
    let files = vec![base; 25];
    let report = RepoReport::from_files(files, TestInclusion::Exclude);

    let options = match mode {
        "overview" => RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
            TestInclusion::Exclude,
        )
        .with_color(ColorPreference::Never),
        "functions_ansi" => RenderOptions::new(
            ViewMode::Functions,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
            TestInclusion::Exclude,
        )
        .with_color(ColorPreference::Always),
        "functions_json" => RenderOptions::new(
            ViewMode::Functions,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
            TestInclusion::Exclude,
        ),
        _ => RenderOptions::new(
            ViewMode::Functions,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
            TestInclusion::Exclude,
        )
        .with_color(ColorPreference::Never),
    };

    bencher.bench_local(move || {
        let mut out = Vec::with_capacity(16 * 1024);
        render(black_box(&report), options, &mut out).expect("render");
        black_box(out);
    });
}
