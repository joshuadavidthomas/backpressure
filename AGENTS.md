# backpressure (`bp`)

Rust Edition 2024 CLI providing Tree-sitter-backed, language-agnostic code quality metrics (`cognitive`, `cyclomatic`, `nesting`, `npath`, `exits`) modeled on Boundary's `baml codequality`.

## Commands

- `just check` — format check, strict Clippy (`-D warnings`), and tests.
- `just lint` — run all `prek` repository hooks.
- `just bp [args]` — run `bp` on this repo itself (`bp lang add --path langs/rust` installs the Rust pack from this checkout).

## Architecture

- `src/cli.rs` + `src/cli/`: the parser, global flags, and exit status in `cli.rs`; one submodule per command (`report`, `diff`, `explain`, `hotspots`, `lang`, `skill`, `selfupdate`) holding its arguments, `after_long_help`, and `run`, with `cli/analysis.rs` for options the analysis commands share. `main.rs` only installs the allocator and calls `Cli::run`.
- `src/render.rs` + `src/render/`: text and JSON output for every command, one submodule per output, with `format.rs` (tables, colour, numbers) and `json.rs` shared. `cli` calls it; it never sees clap.
- `src/lang.rs`: unified `LanguageRegistry` and dynamic Tree-sitter shared library loader (`.dylib`/`.so`/`.dll`) with ABI validation.
- `src/pack.rs` + `src/pack/install.rs`: all-packs architecture (`pack.toml` manifests, catalog derived from every `langs/*/pack.toml` embedded by `build.rs`, XDG pack storage, `bp lang add|list|remove|update|init` with on-install C compilation + ABI/query validation).
- `langs/`: first-party language packs (`rust`, `typescript`, `javascript`, `python`, `go`, `swift`, `c`, `cpp`, `ruby`, `zig`, `java`, `csharp`, `php`, `elixir`, `kotlin`, `bash`, `scala`, `haskell`, `julia`, `ocaml`, `lua`, `dart`, `baml`, `exact`) (tests and benches install and load real packs via `BP_LANGS_DIR` or `target/test-langs` — zero grammar crates in `Cargo.toml`).
- `src/skill.rs`: companion agent skill embedded from `skills/backpressure/SKILL.md`; `bp skill install|show|status|remove` manage it in `~/.agents/skills` and Claude Code's skills directory, never touching a different skill.
- `src/config.rs`: layers installed packs, user config, nearest `.bp.toml`, and `--config <FILE>`.
- `src/query.rs`: executes a language's pre-compiled `.scm` query once per file into a `QueryIndex` of shared `ControlRole` captures.
- `src/metrics.rs`: 100% grammar-agnostic single-pass CST metric engine (`cognitive`, `cyclomatic`, `nesting`, `BigUint` `npath`, `exits`).
- `src/explain.rs`: per-function line-by-line complexity attribution engine powering `bp explain <FILE>` and `bp explain <FILE>:<LINE>`.
- `src/dupes.rs` + `src/dupes/sais.rs`: language-agnostic Tree-sitter leaf-token duplication engine (rolling-hash Bloom pre-filter + SA-IS suffix array + Kasai LCP maximal repeats, diff-aware filtering against changed and untouched repo files).
- `src/diff.rs` + `src/churn.rs` + `src/git.rs`: git-backed complexity/duplication diffs (working tree vs `REF`, two-dot `BASE..HEAD`, three-dot merge-base `BASE...HEAD`) and churn-weighted hotspot ranking (`bp hotspots`, `commits * max_cognitive`).
- Follow strict Clippy (`clippy.toml` + `[lints.clippy]`) and `ast-grep-rules` (prefer enums over `bool` fields/params, `thiserror` error enums, private struct fields, no `mod.rs` files).

## Documentation

Each surface has one job. A change documents itself only where that job lives.

- CLI help (`src/cli.rs`) is the manual. A command or flag is not done until `bp <command> --help` alone explains its behavior, defaults, value meanings, and how to read its output; use the subcommand's `after_long_help` for views, output, and examples. Help on a shared option must make sense on every command that shows it.
- Top-level `bp --help` names commands, not flags: the workflow and the command each step uses, refactoring moves, and exit status.
- `README.md` is for people deciding what `bp` is and why to use it: the pitch, "What you get" (one bullet per capability, no flags), quickstart, install, language packs, and configuration. It does not document flags or usage; that is `bp --help`.
- `skills/backpressure/SKILL.md` points agents at `bp --help` and says when the work is done. It never lists commands or flags, so adding one does not touch it.
- `ROADMAP.md` entries describe capabilities, not flag lists.
- A PR documents only what it changes. `tests/docs.rs` parses every `bp` command shown in the docs and in CLI help, and `just cog --check` keeps README sample output current.
