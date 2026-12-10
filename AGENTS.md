# backpressure (`bp`)

Rust Edition 2024 CLI providing Tree-sitter-backed, language-agnostic code quality metrics (`cognitive`, `cyclomatic`, `nesting`, `npath`, `exits`) modeled on Boundary's `baml codequality`.

## Commands

- `just check` — format check, strict Clippy (`-D warnings`), and tests.
- `just lint` — run all `prek` repository hooks.
- `just bp [args]` — run `bp` on this repo itself (`bp lang add --path langs/rust` installs the Rust pack from this checkout).

## Architecture

- `src/lang.rs`: unified `LanguageRegistry` and dynamic Tree-sitter shared library loader (`.dylib`/`.so`/`.dll`) with ABI validation.
- `src/pack.rs` + `src/pack/install.rs`: all-packs architecture (`pack.toml` manifests, embedded `langs/catalog.toml`, XDG pack storage, `bp lang add|list|remove|update|init` with on-install C compilation + ABI/query validation).
- `langs/`: first-party language packs (`rust`, `typescript`, `javascript`, `python`, `go`, `swift`, `c`, `cpp`, `ruby`, `zig`, `java`, `csharp`, `php`, `elixir`, `kotlin`, `bash`, `scala`, `haskell`, `julia`, `ocaml`, `lua`, `dart`, `baml`, `exact`) and `catalog.toml` (tests and benches install and load real packs via `BP_LANGS_DIR` or `target/test-langs` — zero grammar crates in `Cargo.toml`).
- `src/skill.rs`: companion agent skill embedded from `skills/backpressure/SKILL.md`; `bp skill install|show|status|remove` manage it in `~/.agents/skills` and Claude Code's skills directory, never touching a different skill.
- `src/config.rs`: layers installed packs, user config, nearest `.bp.toml`, and `--config <FILE>`.
- `src/query.rs`: executes a language's pre-compiled `.scm` query once per file into a `QueryIndex` of shared `ControlRole` captures.
- `src/metrics.rs`: 100% grammar-agnostic single-pass CST metric engine (`cognitive`, `cyclomatic`, `nesting`, `BigUint` `npath`, `exits`).
- `src/dupes.rs` + `src/dupes/sais.rs`: language-agnostic Tree-sitter leaf-token duplication engine (rolling-hash Bloom pre-filter + SA-IS suffix array + Kasai LCP maximal repeats, diff-aware filtering against changed and untouched repo files).
- Follow strict Clippy (`clippy.toml` + `[lints.clippy]`) and `ast-grep-rules` (prefer enums over `bool` fields/params, `thiserror` error enums, private struct fields, no `mod.rs` files).
