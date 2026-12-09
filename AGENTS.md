# backpressure (`bp`)

Rust Edition 2024 CLI providing Tree-sitter-backed, language-agnostic code quality metrics (`cognitive`, `cyclomatic`, `nesting`, `npath`, `exits`) modeled on Boundary's `baml codequality`.

## Commands

- `just check` — format check, strict Clippy (`-D warnings`), and tests.
- `just bp [args]` — run `bp` on this repo itself.

## Architecture

- `src/lang.rs` + `src/lang/builtin.rs` + `src/lang/dynamic.rs`: unified `LanguageRegistry` holding both first-party built-in languages and dynamically loaded Tree-sitter shared libraries (`.dylib`/`.so`).
- `src/config.rs`: loads user config, nearest `.bp.toml`, and `--config <FILE>` to register external languages or override `.scm` queries.
- `src/query.rs`: executes a language's pre-compiled `.scm` query once per file into a `QueryIndex` of shared `ControlRole` captures.
- `src/metrics.rs`: 100% grammar-agnostic single-pass CST metric engine (`cognitive`, `cyclomatic`, `nesting`, `BigUint` `npath`, `exits`).
- Follow strict Clippy (`clippy.toml` + `[lints.clippy]`) and `ast-grep-rules` (prefer enums over `bool` fields/params, `thiserror` error enums, private struct fields, no `mod.rs` files).
