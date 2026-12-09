# Architecture

`backpressure` (`bp`) is a single-binary, Tree-sitter-powered code quality analyzer in Rust. Its primary audience is coding agents (and humans reviewing agent work): it produces compact, deterministic complexity metrics across any language without requiring language servers, compilers, or per-language AST visitors in Rust.

## Pipeline

```text
Paths + .gitignore + globs
  │
  ▼  src/walk.rs (ignore::WalkBuilder::build_parallel + ThreadBatch)
Raw file bytes (&[u8])
  │
  ▼  src/lang.rs (LanguageRegistry: built-in + dynamic .bp.toml plugins)
LanguageSpec (Tree-sitter Language + compiled Query + Vec<CaptureKind>)
  │
  ▼  src/metrics.rs (thread-local CachedParser)
Tree-sitter CST
  │
  ▼  src/query.rs (QueryIndex: node-id -> ControlRole, sorted decl/flow offsets)
QueryIndex
  │
  ▼  src/metrics.rs (single-pass CST metric walk with byte-range pruning)
FileMetrics / FunctionMetrics
  │
  ├──▶ src/diff.rs (optional git ref comparison via `git show <ref>:<path>`)
  └──▶ src/report.rs (TabWriter + termcolor tables or versioned JSON)
```

## Module Map

| Path | Responsibility |
|---|---|
| `src/main.rs` | CLI entrypoint, config/registry loading, dispatch to walk/diff/report |
| `src/cli.rs` | `clap` derive definitions, output modes, color preferences |
| `src/config.rs` | Layered TOML configuration (`~/.config/backpressure/config.toml`, nearest `.bp.toml`, `--config`) |
| `src/error.rs` | Structured `thiserror` error enum |
| `src/lang.rs` | `LanguageRegistry`, `LanguageSpec`, path/bundle filtering, test glob matching |
| `src/lang/builtin.rs` | Embedded built-in grammars (`rust`, `typescript`, `tsx`, `javascript`, `python`, `go`, `swift`) and `include_str!` queries |
| `src/lang/dynamic.rs` | Runtime loader (`libloading`) for external Tree-sitter shared libraries (`.dylib`/`.so`) and `.scm` query files |
| `src/lang/queries/*.scm` | Declarative Tree-sitter queries mapping grammar nodes to `bp`'s capture vocabulary |
| `src/query.rs` | Pre-resolved `CaptureKind` lookup table, `QueryIndex`, sorted capture byte-offset lists, interval-merged comment line counter |
| `src/metrics.rs` | Thread-local `CachedParser`, grammar-agnostic CST walker computing all five metrics, `NPathAcc` (`u64` fast path + `BigUint` promotion), repo aggregation |
| `src/walk.rs` | Parallel directory traversal (`ignore::WalkBuilder::build_parallel`) with `OverrideBuilder` globs and per-thread result batching (`ThreadBatch`) |
| `src/diff.rs` | Git working-tree vs. ref comparison (`--diff [REF]`) matching functions by name/span to report added, modified, and removed deltas |
| `src/report.rs` | Compact overview/file/function/diff renderers using `tabwriter` + `termcolor` with stack-allocated numeric formatting, plus `--json` |

## Grammar-Agnostic Query Vocabulary

Every language — built-in or dynamically loaded via `.bp.toml` — maps its Tree-sitter CST nodes into the same capture set:

| Capture | Meaning |
|---|---|
| `@function`, `@function.name` | Named functions, methods, top-level bound arrow functions |
| `@lambda` | Nested anonymous closures (increments nesting depth inside body without adding +1 cognitive penalty itself) |
| `@branch.if`, `@branch.elif`, `@branch.else` | Conditional branches (`elif` stays at the same nesting level as its `if`) |
| `@branch.switch`, `@branch.arm`, `@branch.arm.default` | `match`/`switch` constructs and arms (`match` itself adds one cognitive increment; non-default arms add cyclomatic branches) |
| `@branch.ternary`, `@branch.catch` | Ternary expressions and exception handlers |
| `@loop` | `for`, `while`, `loop`, `do` |
| `@logical.and`, `@logical.or` | Short-circuit boolean operators (runs of identical operators add +1 cognitive; each operator adds +1 cyclomatic) |
| `@exit` | Explicit early exits (`return`, `throw`, `raise`) |
| `@jump.labeled` | Labeled `break`, `continue`, `goto` |
| `@test`, `@test.scope` | Individual test functions and test modules (e.g., `#[cfg(test)]`) |
| `@comment` | Comment nodes for accurate code/comment line breakdown |

Because `src/metrics.rs` only consults `QueryIndex`, adding a new language requires no Rust changes to the metric engine.

### Drop Ordering for Dynamic Grammars

In `LanguageSpec`, `query` and `ts_language` are declared **before** `library: Option<Arc<Library>>`. Rust drops struct fields in declaration order, ensuring Tree-sitter C objects release their references before `libloading` invokes `dlclose`.

## Metrics & Invariants

All five metrics are computed in a single CST traversal per function:

- **Cognitive complexity** (SonarSource v1.7): structural (`+1 + nesting`) for `if`, loops, `switch`/`match`, `catch`, ternary; hybrid (`+1`, no nesting penalty) for `else if` / `else`; fundamental (`+1`) for labeled jumps and transitions in logical operator runs.
- **Cyclomatic complexity** (McCabe): starts at `1`, `+1` per decision point (`if`, `elif`, non-default arm, loop, `catch`, ternary, short-circuit boolean operator).
- **Nesting depth**: maximum control-flow nesting depth inside the function body (`0` for flat functions).
- **NPath complexity** (Nejmeh 1988): multiplicative across sequential statements, additive across branches. Stored in `NPathAcc`, which stays on the stack as `u64` and only promotes to `num_bigint::BigUint` on overflow.
- **Exits**: explicit early exits plus `1` if control can reach the end of the function implicitly (minimum `1` per function).

## Performance Design

Benchmarks live in `benches/pipeline.rs` and `benches/walk.rs` (`divan` + `AllocProfiler`, tracked via CodSpeed):

1. **Raw byte parsing (`bstr`):** `analyze_bytes` passes `&[u8]` directly to Tree-sitter without UTF-8 validation or string copies.
2. **Thread-local reuse:** `Parser` (with cached `Language` to skip redundant `set_language` calls) and `QueryCursor` are reused per thread.
3. **Pre-resolved captures & subtree pruning:** `CaptureKind` is resolved once when compiling a language query, and sorted `decl_offsets`/`flow_offsets` let `FileCollector`, `walk_flow`, and `compute_node_npath` skip entire CST subtrees with no relevant captures via binary search.
4. **Low-allocation data model:** `FileMetrics` and `FunctionMetrics` share `Arc<Utf8Path>` and `Arc<str>` across functions in a file; comment lines are counted by merging sorted row intervals rather than hashing every row; parallel walks accumulate into per-thread `ThreadBatch` buffers before flushing once on drop.
5. **Stack-buffered table rendering:** `src/report.rs` formats comma-separated integers and `file:line` cells directly into `termcolor::Buffer` scratch space instead of allocating per-cell `String`s.
