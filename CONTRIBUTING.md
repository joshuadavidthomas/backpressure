# Contributing

## Development Environment

This repository uses [`devenv`](https://devenv.sh/) to provide the pinned Rust toolchain (from `rust-toolchain.toml`), nightly `rustfmt` (for `.rustfmt.toml` import grouping), `just`, `prek`, `zizmor`, and `cargo-insta`:

```bash
devenv shell
# Or enable automatic activation with direnv:
direnv allow
```

If you prefer not to use Nix/`devenv`, install the stable toolchain declared in `rust-toolchain.toml` via `rustup` along with `just` and `prek`. Note that `.rustfmt.toml` uses unstable import-grouping options (`StdExternalCrate`, `Item`, `Vertical`), so formatting outside `devenv` requires a nightly `rustfmt` (`RUSTFMT=$(rustup which --toolchain nightly rustfmt) just fmt`).

## Common Commands

Run `just` to list all recipes:

| Command | What it runs |
|---|---|
| `just check` | `cargo fmt --all --check`, strict Clippy (`--all-targets --all-features --benches -D warnings`), and all tests |
| `just fmt` | Format all Rust files with the configured `.rustfmt.toml` |
| `just clippy` | Run Clippy across lib, bins, tests, and benches |
| `just test` | Run unit, integration, snapshot, and property tests (`PROPTEST_CASES=5000 just test --test properties` for heavier local runs) |
| `just lint` | Run all `prek` hooks (`pre-commit-hooks`, `ast-grep-rules`, `zizmor`, `jactionlint`, `just --fmt --check`, `cargo fmt`, `cargo clippy`) |
| `just bench` | Run `divan` CPU and allocation benchmarks (`pipeline` and `walk`) |
| `just bp [ARGS...]` | Run `bp` directly via `cargo run` |

## Code Conventions

- **Rust Edition 2024** with strict `[lints.clippy]` (`pedantic` + restriction lints in `Cargo.toml` and `clippy.toml`) and `ast-grep-rules` (`rust`, `clippy`).
- **Prefer enums over booleans** in struct fields, function parameters, and call-site arguments (`TestInclusion::Include` instead of `true`).
- **Keep struct fields private** with explicit accessors, and use `thiserror` error enums in `src/error.rs`.
- **No `mod.rs` files** (`clippy::mod_module_files = "warn"`): use `src/foo.rs` alongside `src/foo/bar.rs`.
- **No `unwrap` / `expect` in production code** (allowed in tests via `clippy.toml`).
- **Snapshots:** Update `insta` snapshots intentionally with `cargo insta review`.

## Adding a Language

### Via `.bp.toml` (external / experimental grammars)
You do not need to modify Rust code to support a new Tree-sitter grammar. Point `.bp.toml` at the compiled `.dylib`/`.so` and a `.scm` query mapping the grammar's nodes to `bp`'s capture vocabulary (see `examples/exact/` and `ARCHITECTURE.md`).

### As a Built-in Language
1. Add the `tree-sitter-<lang>` crate to `Cargo.toml`.
2. Add `src/lang/queries/<lang>.scm` using the standard capture vocabulary in `ARCHITECTURE.md`.
3. Register the language in `src/lang/builtin.rs`.
4. Add golden metric tests in `tests/metrics.rs` (including nested vs. flattened cognitive complexity, `else if` chains, and test detection) and add the language to `tests/properties.rs` and `benches/pipeline.rs`.
