use std::collections::HashSet;
use std::num::NonZeroUsize;

use backpressure::lang::LanguageRegistry;
use backpressure::walk::WalkOptions;
use backpressure::walk::analyze_paths;
use camino::Utf8PathBuf;
use divan::AllocProfiler;
use divan::Bencher;
use divan::black_box;

#[path = "../tests/support/registry.rs"]
mod support;

#[global_allocator]
static ALLOC: AllocProfiler = AllocProfiler::system();

fn main() {
    divan::main();
}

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

// One thread, which walks on the calling thread in file-name order: with worker threads, peak
// memory depends on scheduling, runner core count, and the filesystem's directory order.
fn walk_options() -> WalkOptions {
    WalkOptions::new(HashSet::new()).with_threads(NonZeroUsize::MIN)
}

/// End-to-end single-threaded scan of the frozen multi-language fixture tree.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn walk_fixture_tree(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures/tree");
    let options = walk_options();

    bencher.bench_local(move || {
        let report = analyze_paths(black_box(std::slice::from_ref(&root)), &registry, &options)
            .expect("walk");
        black_box(report);
    });
}

/// End-to-end single-threaded scan skipping token extraction and duplication (used by text `--by file`/`--by function`).
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn walk_fixture_tree_without_duplication(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures/tree");
    let options = walk_options().without_duplication();

    bencher.bench_local(move || {
        let report = analyze_paths(black_box(std::slice::from_ref(&root)), &registry, &options)
            .expect("walk");
        black_box(report);
    });
}
