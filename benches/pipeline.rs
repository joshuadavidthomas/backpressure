use std::collections::HashSet;
use std::fmt::Write as _;
use std::num::NonZeroUsize;

use backpressure::dupes::DuplicationConfig;
use backpressure::dupes::FileTokenInput;
use backpressure::dupes::TokenNormalization;
use backpressure::dupes::detect_duplicates;
use backpressure::dupes::extract_tokens;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::metrics::FileMetrics;
use backpressure::metrics::MetricKind;
use backpressure::metrics::RepoReport;
use backpressure::metrics::analyze_bytes;
use backpressure::query::QueryIndex;
use backpressure::report::ColorPreference;
use backpressure::report::OutputFormat;
use backpressure::report::RenderOptions;
use backpressure::report::ViewMode;
use backpressure::report::render;
use backpressure::walk::WalkOptions;
use backpressure::walk::analyze_paths;
use camino::Utf8Path;
use camino::Utf8PathBuf;
use divan::AllocProfiler;
use divan::Bencher;
use divan::black_box;
use divan::counter::BytesCount;
use divan::counter::ItemsCount;
use tree_sitter::Parser;

#[path = "../tests/support/registry.rs"]
mod support;

#[global_allocator]
static ALLOC: AllocProfiler = AllocProfiler::system();

fn main() {
    divan::main();
}

const RUST_SAMPLE: &str = include_str!("fixtures/sample.rs");
const TS_SAMPLE: &str = include_str!("fixtures/tree/typescript/hono/context.ts");
const PYTHON_SAMPLE: &str = include_str!("fixtures/tree/python/requests/models.py");
const GO_SAMPLE: &str = include_str!("fixtures/tree/go/cobra/command.go");
const SWIFT_SAMPLE: &str =
    include_str!("fixtures/tree/swift/swift-argument-parser/SplitArguments.swift");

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

/// Baseline: Tree-sitter parsing alone on `sample.rs`.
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

/// Isolate Tree-sitter leaf-token extraction on a pre-parsed tree + `QueryIndex`.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn stage_2b_extract_tokens(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let compiled = spec.compiled().expect("compiled rust");
    let bytes = RUST_SAMPLE.as_bytes();
    let mut parser = Parser::new();
    parser
        .set_language(compiled.ts_language())
        .expect("set lang");
    let tree = parser.parse(bytes, None).expect("parse");
    let index = QueryIndex::build(compiled, &tree, bytes);

    bencher
        .counter(BytesCount::of_slice(bytes))
        .bench_local(move || {
            let tokens = extract_tokens(
                black_box(&tree),
                black_box(bytes),
                black_box(&index),
                TokenNormalization::Exact,
            );
            black_box(tokens);
        });
}

/// Normalized leaf-token extraction on the same tree: normalized hashes, verbatim hashes, and
/// branch starts.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn stage_2b_extract_tokens_normalized(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let compiled = spec.compiled().expect("compiled rust");
    let bytes = RUST_SAMPLE.as_bytes();
    let mut parser = Parser::new();
    parser
        .set_language(compiled.ts_language())
        .expect("set lang");
    let tree = parser.parse(bytes, None).expect("parse");
    let index = QueryIndex::build(compiled, &tree, bytes);

    bencher
        .counter(BytesCount::of_slice(bytes))
        .bench_local(move || {
            let tokens = extract_tokens(
                black_box(&tree),
                black_box(bytes),
                black_box(&index),
                TokenNormalization::Normalized,
            );
            black_box(tokens);
        });
}

/// Full single-file pipeline (`Parser::parse` + `QueryIndex::build` + CST metrics + token extraction) on `sample.rs`.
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

/// Compare per-language analysis throughput on one real file per language from the fixture tree.
#[divan::bench(args = ["typescript", "python", "go", "swift"])]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn analyze_by_language(bencher: Bencher<'_, '_>, lang: &str) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new(lang)).expect("pack lang");
    let (path, sample) = match lang {
        "typescript" => ("context.ts", TS_SAMPLE),
        "python" => ("models.py", PYTHON_SAMPLE),
        "go" => ("command.go", GO_SAMPLE),
        _ => ("SplitArguments.swift", SWIFT_SAMPLE),
    };
    let bytes = sample.as_bytes();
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

/// Benchmark `detect_duplicates` alone on the pre-parsed frozen multi-language fixture tree.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn dupes_detect_fixture_tree(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures/tree");
    let options = WalkOptions::new(HashSet::new()).with_threads(NonZeroUsize::MIN);
    let report = analyze_paths(std::slice::from_ref(&root), &registry, &options).expect("walk");
    let files = report.file_metrics().to_vec();
    let total_lines = report.lines();
    let total_tokens: usize = files.iter().map(|f| f.tokens().len()).sum();
    // One thread, so the languages run in turn on the calling thread: worker threads would make
    // the measured work and peak memory depend on scheduling and runner core count.
    let config = DuplicationConfig::default().with_threads(NonZeroUsize::MIN);

    bencher
        .counter(ItemsCount::new(total_tokens))
        .bench_local(move || {
            let inputs: Vec<FileTokenInput<'_>> =
                files.iter().map(FileMetrics::token_input).collect();
            let dup = detect_duplicates(black_box(&inputs), total_lines, config);
            black_box(dup);
        });
}

/// `detect_duplicates` with `--normalized` on the frozen fixture tree: an exact pass over
/// verbatim hashes, then a normalized pass that keeps matches containing a branch.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn dupes_detect_fixture_tree_normalized(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures/tree");
    // One thread, for the same reason as `dupes_detect_fixture_tree`.
    let config = DuplicationConfig::default()
        .with_normalization(TokenNormalization::Normalized)
        .with_threads(NonZeroUsize::MIN);
    let options = WalkOptions::new(HashSet::new())
        .with_threads(NonZeroUsize::MIN)
        .with_duplication(config);
    let report = analyze_paths(std::slice::from_ref(&root), &registry, &options).expect("walk");
    let files = report.file_metrics().to_vec();
    let total_lines = report.lines();
    let total_tokens: usize = files.iter().map(|f| f.tokens().len()).sum();

    bencher
        .counter(ItemsCount::new(total_tokens))
        .bench_local(move || {
            let inputs: Vec<FileTokenInput<'_>> =
                files.iter().map(FileMetrics::token_input).collect();
            let dup = detect_duplicates(black_box(&inputs), total_lines, config);
            black_box(dup);
        });
}

#[expect(clippy::expect_used, reason = "Benchmark fixture builder")]
fn synth_rust_corpus(file_count: usize, registry: &LanguageRegistry) -> (Vec<FileMetrics>, usize) {
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let mut files = Vec::with_capacity(file_count);
    let mut total_lines = 0usize;

    for file_idx in 0..file_count {
        let mut src = String::with_capacity(2048);
        // Unique functions per file plus a shared block every 5th file to exercise realistic clustering.
        for fn_idx in 0..8 {
            let tag = file_idx * 100 + fn_idx;
            writeln!(
                src,
                "fn compute_{tag}(input_{tag}: i64, limit_{tag}: i64) -> i64 {{\n\
                 \x20   let mut total_{tag} = input_{tag} + {tag};\n\
                 \x20   for step_{tag} in 0..limit_{tag} {{\n\
                 \x20       if step_{tag} % 3 == 0 {{\n\
                 \x20           total_{tag} += step_{tag} * {tag};\n\
                 \x20       }} else {{\n\
                 \x20           total_{tag} -= step_{tag};\n\
                 \x20       }}\n\
                 \x20   }}\n\
                 \x20   total_{tag}\n\
                 }}\n"
            )
            .expect("write");
        }
        if file_idx % 5 == 0 {
            let group = file_idx % 3;
            writeln!(
                src,
                "fn shared_setup_{group}(req: &Request, cfg: &Config) -> Option<String> {{\n\
                 \x20   let profile = req.user_profile().or_else(|| cfg.default_profile())?;\n\
                 \x20   let client_id = profile.client_id().filter(|id| !id.is_empty())?;\n\
                 \x20   let scope = call_context(CallSource::Interactive, client_id.to_string());\n\
                 \x20   scope.enter();\n\
                 \x20   Some(client_id.to_owned())\n\
                 }}\n"
            )
            .expect("write");
        }
        let path = Utf8PathBuf::from(format!("src/mod_{file_idx:03}.rs"));
        let metrics = analyze_bytes(&path, spec, src.as_bytes()).expect("analyze");
        total_lines += metrics.lines();
        files.push(metrics);
    }

    (files, total_lines)
}

/// Measure suffix-array + LCP + clustering scaling across 10, 50, and 200 single-language files.
#[divan::bench(args = [10, 50, 200])]
fn dupes_scale_files(bencher: Bencher<'_, '_>, file_count: usize) {
    let registry = pack_registry();
    let (files, total_lines) = synth_rust_corpus(file_count, &registry);
    let total_tokens: usize = files.iter().map(|f| f.tokens().len()).sum();
    let config = DuplicationConfig::default();

    bencher
        .counter(ItemsCount::new(total_tokens))
        .bench_local(move || {
            let inputs: Vec<FileTokenInput<'_>> =
                files.iter().map(FileMetrics::token_input).collect();
            let dup = detect_duplicates(black_box(&inputs), total_lines, config);
            black_box(dup);
        });
}

/// Stress test duplication detection on pathological patterns: heavy cross-file clones and
/// highly periodic single-file repetition.
#[divan::bench(args = ["heavy_clones", "periodic"])]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn dupes_stress(bencher: Bencher<'_, '_>, pattern: &str) {
    let registry = pack_registry();
    let spec = registry.get(&LanguageSlug::new("rust")).expect("rust");
    let files: Vec<FileMetrics> = if pattern == "heavy_clones" {
        (0..25)
            .map(|idx| {
                let path = Utf8PathBuf::from(format!("src/copy_{idx:02}.rs"));
                analyze_bytes(&path, spec, RUST_SAMPLE.as_bytes()).expect("analyze")
            })
            .collect()
    } else {
        let mut src = String::from("fn periodic() {\n");
        for _ in 0..1_000 {
            src.push_str("    let x = compute_value(1, 2, 3);\n");
        }
        src.push_str("}\n");
        vec![
            analyze_bytes(Utf8Path::new("src/periodic.rs"), spec, src.as_bytes()).expect("analyze"),
        ]
    };
    let total_lines: usize = files.iter().map(FileMetrics::lines).sum();
    let total_tokens: usize = files.iter().map(|f| f.tokens().len()).sum();
    let config = DuplicationConfig::default();

    bencher
        .counter(ItemsCount::new(total_tokens))
        .bench_local(move || {
            let inputs: Vec<FileTokenInput<'_>> =
                files.iter().map(FileMetrics::token_input).collect();
            let dup = detect_duplicates(black_box(&inputs), total_lines, config);
            black_box(dup);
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
    let report = RepoReport::from_files(files);

    let options = match mode {
        "overview" => RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_color(ColorPreference::Never),
        "functions_ansi" => RenderOptions::new(
            ViewMode::Functions,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_color(ColorPreference::Always),
        "functions_json" => RenderOptions::new(
            ViewMode::Functions,
            OutputFormat::Json,
            MetricKind::Cognitive,
            None,
        ),
        _ => RenderOptions::new(
            ViewMode::Functions,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_color(ColorPreference::Never),
    };

    bencher.bench_local(move || {
        let mut out = Vec::with_capacity(16 * 1024);
        render(black_box(&report), options, &mut out).expect("render");
        black_box(out);
    });
}
