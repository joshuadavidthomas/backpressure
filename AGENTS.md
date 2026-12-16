# backpressure (`bp`)

Rust Edition 2024 CLI providing Tree-sitter-backed, language-agnostic code quality metrics modeled on Boundary's `baml codequality`.

## Commands

- `just check` — format check, strict Clippy (`-D warnings`), and tests.
- `just lint` — all `prek` repository hooks.
- `just bp [args]` — run `bp` on this repo (`bp lang add --path langs/rust` installs the Rust pack from this checkout).

## Boundaries & Conventions

- `src/cli.rs` + `src/cli/` own clap parsing and call `src/render.rs` + `src/render/`, which stay decoupled from clap. `main.rs` only installs the allocator and calls `Cli::run`.
- All-packs architecture: zero grammar crates in `Cargo.toml`. `build.rs` embeds every `langs/*/pack.toml`; tests and benches install and load real packs via `BP_LANGS_DIR` or `target/test-langs`.
- Config layers apply in order: installed packs → user config → nearest `.bp.toml` → `--config <FILE>`.
- `src/skill.rs` embeds `skills/backpressure/SKILL.md` and modifies only `backpressure`'s own skill directory under `~/.agents/skills` and Claude Code's skills directory.
- `integrations/swamp/` is the `@josh/backpressure` Swamp extension (TypeScript). It reads `bp --json` output, so a change to that JSON or its `schema_version` updates the extension too. `just swamp` checks it.
- Write idiomatic Rust that satisfies strict Clippy and `ast-grep-rules`: use enums over `bool` fields/params, `thiserror` error enums, private struct fields with accessors, and `foo.rs` + `foo/bar.rs` modules.
- Read [CONTRIBUTING.md](CONTRIBUTING.md) when adding a language pack, updating snapshots, or cutting a release.

## Documentation

Each surface has one job. Document a change only where that job lives.

- **CLI help (`src/cli.rs` + `src/cli/`)** is the manual: `bp <command> --help` (using `after_long_help` for views, output, and examples) must fully explain behavior, defaults, value meanings, and output. Help on a shared option must hold on every command that shows it.
- **Top-level `bp --help`** states the triage workflow (naming the command for each step), refactoring moves, and exit status.
- **`README.md`** is for people evaluating `bp`: the pitch, "What you get" (one bullet per capability), quickstart, install, language packs, and configuration.
- **`skills/backpressure/SKILL.md`** points agents to `bp --help` and defines when work is done; leave command and flag details to `bp --help`.
- **`ROADMAP.md`** records capabilities.
- Keep PR doc edits scoped to the PR's changes. Verify with `tests/docs.rs` (included in `just check`) and `just cog --check` for README samples.
