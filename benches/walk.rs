use std::collections::HashSet;
use std::num::NonZeroUsize;

use backpressure::lang::LanguageRegistry;
use backpressure::metrics::TestInclusion;
use backpressure::walk::WalkOptions;
use backpressure::walk::analyze_paths;
use camino::Utf8PathBuf;
use divan::AllocProfiler;
use divan::Bencher;
use divan::black_box;
use divan::counter::BytesCount;

#[path = "../tests/support/registry.rs"]
mod support;

#[global_allocator]
static ALLOC: AllocProfiler = AllocProfiler::system();

fn main() {
    divan::main();
}

const RUST_FILE: &str = r"
pub fn process(items: &[i32], limit: i32) -> i32 {
    if items.is_empty() || limit <= 0 {
        return 0;
    }
    let mut total = 0;
    for &item in items {
        if item < 0 {
            continue;
        } else if item > limit {
            total += limit;
        } else {
            total += item;
        }
    }
    total
}
";

const TS_FILE: &str = r"
export function evaluate(values: number[], threshold: number): number {
  if (values.length === 0) {
    return 0;
  }
  let acc = 0;
  for (const v of values) {
    if (v > threshold) {
      acc += v * 2;
    } else if (v > 0) {
      acc += v;
    }
  }
  return acc;
}
";

const PY_FILE: &str = r"
def score_items(items, limit):
    if not items or limit <= 0:
        return 0
    total = 0
    for item in items:
        if item < 0:
            continue
        elif item > limit:
            total += limit
        else:
            total += item
    return total
";

const GO_FILE: &str = r"
package bench

func Score(items []int, limit int) int {
	if len(items) == 0 || limit <= 0 {
		return 0
	}
	total := 0
	for _, item := range items {
		if item < 0 {
			continue
		} else if item > limit {
			total += limit
		} else {
			total += item
		}
	}
	return total
}
";

const SWIFT_FILE: &str = r"
func scoreItems(_ items: [Int], limit: Int) -> Int {
    guard !items.isEmpty, limit > 0 else {
        return 0
    }
    var total = 0
    for item in items {
        if item < 0 {
            continue
        } else if item > limit {
            total += limit
        } else {
            total += item
        }
    }
    return total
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

// One walker thread: with one per core, peak memory depends on how many files are in flight at
// once, which changes with scheduling and runner core count.
fn walk_options() -> WalkOptions {
    WalkOptions::new(HashSet::new(), TestInclusion::Exclude).with_threads(NonZeroUsize::MIN)
}

/// End-to-end single-threaded scan of `backpressure`'s own `src/` directory.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn walk_self_src(bencher: Bencher<'_, '_>) {
    let registry = pack_registry();
    let root = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let options = walk_options();

    bencher.bench_local(move || {
        let report = analyze_paths(black_box(std::slice::from_ref(&root)), &registry, &options)
            .expect("walk");
        black_box(report);
    });
}

/// End-to-end single-threaded scan of a 100-file mixed-language synthetic repository.
#[divan::bench]
#[expect(clippy::expect_used, reason = "Benchmark setup")]
fn walk_synthetic_100_files(bencher: Bencher<'_, '_>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let templates = [
        ("rs", RUST_FILE),
        ("ts", TS_FILE),
        ("py", PY_FILE),
        ("go", GO_FILE),
        ("swift", SWIFT_FILE),
    ];

    let mut total_bytes = 0usize;
    for i in 0..100 {
        let (ext, content) = templates[i % templates.len()];
        let subdir = dir.path().join(format!("pkg_{}", i % 10));
        std::fs::create_dir_all(&subdir).expect("mkdir");
        let body = content.repeat(5);
        total_bytes += body.len();
        std::fs::write(subdir.join(format!("mod_{i}.{ext}")), body).expect("write");
    }

    let registry = pack_registry();
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let options = walk_options();

    bencher
        .counter(BytesCount::new(total_bytes))
        .bench_local(move || {
            let report = analyze_paths(black_box(std::slice::from_ref(&root)), &registry, &options)
                .expect("walk");
            black_box(report);
        });
}
