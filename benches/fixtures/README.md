# Benchmark fixtures

Frozen real-world source files that the benchmarks in `benches/` read. The inputs stay
fixed across commits, so when a benchmark's result changes in CodSpeed, the code under test
changed, not its input. Don't edit these files. To refresh one, replace it, update the table
below in the same commit, and expect CodSpeed to compare the affected benchmarks against a
new baseline.

| Benchmark | Input |
|---|---|
| `pipeline::stage_*`, `pipeline::report_render` | `sample.rs`, a copy of this repository's `src/metrics.rs` at 829e97d |
| `pipeline::analyze_by_language` | `tree/typescript/hono/context.ts`, `tree/python/requests/models.py`, `tree/go/cobra/command.go`, `tree/swift/swift-argument-parser/SplitArguments.swift` |
| `walk::walk_fixture_tree` | everything under `tree/` |

`tree/` is a plain directory laid out like a small multi-language project:

| Path | Source | Commit | License |
|---|---|---|---|
| `tree/rust/` | `src/report.rs`, `src/diff.rs`, `src/walk.rs` from this repository | 998cdfe | MIT, this repository's |
| `tree/typescript/hono/` | [honojs/hono](https://github.com/honojs/hono) `src/context.ts`, `src/request.ts`, `src/hono-base.ts`, `src/router/trie-router/node.ts` (saved as `trie-router-node.ts`) | f2d18687692ee6300620f80f392f9eaea2c1ab29 | MIT |
| `tree/python/requests/` | [psf/requests](https://github.com/psf/requests) `src/requests/models.py`, `src/requests/sessions.py` | 76dfda3dbbe33933fa68700320ad889a3b97aa6a | Apache-2.0 |
| `tree/go/cobra/` | [spf13/cobra](https://github.com/spf13/cobra) `command.go`, `args.go` | adbc8813901bba65827259daa8e22ff94ec1f30e | Apache-2.0 |
| `tree/swift/swift-argument-parser/` | [apple/swift-argument-parser](https://github.com/apple/swift-argument-parser) `Sources/ArgumentParser/Parsing/CommandParser.swift`, `SplitArguments.swift`, `ArgumentSet.swift` | 56a2bc5f22e05cce8d3dfddda6112bd7aca01141 | Apache-2.0 |

File contents are byte-for-byte copies of the source commit, so the whitespace hooks skip
`tree/`. Each third-party directory keeps its project's `LICENSE`, and `NOTICE` where the
project has one.
