# Contributing

## Development Environment

This repository uses [`devenv`](https://devenv.sh/) to provide the pinned Rust toolchain (from `rust-toolchain.toml`), nightly `rustfmt` (for `.rustfmt.toml` import grouping), `just`, `prek`, `zizmor`, `deno` (for the Swamp extension), and `cargo-insta`:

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
| `just swamp` | Format-check, lint, type-check, and test the Swamp extension in `integrations/swamp/` against this checkout's `bp` |
| `just cog` | Regenerate the README's sample output with [cog](https://cog.readthedocs.io) (`just cog --check` verifies it; CI runs the check) |

## Code Conventions

- **Rust Edition 2024** with strict `[lints.clippy]` (`pedantic` + restriction lints in `Cargo.toml` and `clippy.toml`) and `ast-grep-rules` (`rust`, `clippy`).
- **Prefer enums over booleans** in struct fields, function parameters, and call-site arguments (`OutputFormat::Json` instead of `true`).
- **Keep struct fields private** with explicit accessors, and use `thiserror` error enums in `src/error.rs`.
- **No `mod.rs` files** (`clippy::mod_module_files = "warn"`): use `src/foo.rs` alongside `src/foo/bar.rs`.
- **No `unwrap` / `expect` in production code** (allowed in tests via `clippy.toml`).
- **Snapshots:** Update `insta` snapshots intentionally with `cargo insta review`.

## Adding a Language Pack

Every language in `bp` is a first-class pack (`pack.toml` + `.scm` query + Tree-sitter grammar) with zero Rust code changes needed in the metric engine:

### Authoring a Custom Pack
Run `bp lang init ./my-lang` to scaffold a starter `pack.toml` and `my-lang.scm` (see `src/query.rs` for the full capture vocabulary and `langs/` for examples), then test it locally with:

```bash
bp lang add --path ./my-lang
```

You can also point `.bp.toml` directly at a prebuilt `.dylib`/`.so` and `.scm` file without installing a pack (see `README.md`).

### Capture Policy

Every pack applies these rules, so the same construct scores the same in every language. Captures match syntax, not resolved names: a local function or variable that shadows a built-in (`panic`, `raise`, `error`) is captured too.

- **Exits (`@exit`):** Capture exit keywords and statements (`return`, `throw`, `raise`, `exit`), plus never-returning built-ins that can be called unqualified without an import (Rust `panic!`, Go `panic`, Zig `@panic` and `unreachable`, Swift `fatalError`, Kotlin `TODO`). Don't capture library-qualified calls (`os.Exit`, `sys.exit`, `process.exit`, `log.Fatal`, `std::panic!`), conditional propagation (Rust `?`, Zig `try`, Odin `or_return`), or generator `yield`. `@exit` affects only the `exits` metric and never cognitive complexity, as in Sonar's [Cognitive Complexity](https://www.sonarsource.com/docs/CognitiveComplexity.pdf) v1.7 ("Jumps to labels").
- **Fallback operators:** Don't capture null-coalescing, Elvis, or value-fallback operators (`??`, `?:`, `orelse`, Odin `or_else`), following Sonar v1.7 ("Ignore shorthand"). Zig `catch` is different: it is Zig's error-handling construct, so its handler stays `@branch.catch` even for a plain value (`x catch default`), following Sonar v1.7 ("Catches").
- **Comprehensions:** Capture each generator (`for` clause) as `@loop` and each filter predicate as `@branch.if`. Where the predicate's node kind is shared with other code (Haskell's `boolean`), anchor it under the comprehension or qualifier parent. Sibling clauses don't nest inside each other in the tree, so a second generator or filter doesn't gain nesting from the first; Python, Julia, Starlark, and Haskell all share this limit.
- **Bound anonymous functions and executable tests:** Every executable body belongs to exactly one reported function. Capture executable test blocks (Zig `test_declaration`) as `@function`. An anonymous function bound to a name at module, package, or class scope is a `@function` named after the binding; one bound inside a function stays a `@lambda` of that function. JavaScript, TypeScript, Lua, and Luau are the exception: binding a variable is how they spell a named function, so their bindings stay `@function` at every scope.

See the capture vocabulary in `src/query.rs` for what each capture means to the metric engine.

### Adding to the Official Pack Catalog
1. Add `langs/<name>/pack.toml` (pinned to a tag or full commit SHA with committed `src/parser.c`) and `langs/<name>/<name>.scm`.
2. Run `just cog` to regenerate the catalog table in `README.md`. The binary builds its catalog from every `langs/*/pack.toml`, so there is no separate index to edit; set `display` under `[pack]` if no language's slug matches the pack name.
3. Run `just check` (which compiles, ABI-checks, query-validates, and property-fuzzes every pack under `langs/`) and verify `bp report --by function` on representative sample code for the language.

## Cutting a Release

Pushing a `vX.Y.Z` or `vX.Y.Z-rcN` tag runs `.github/workflows/release.yml`. It reruns lint and tests on the tag, builds and attests binaries for six targets, smoke-tests one, drafts the GitHub release, publishes the crate to crates.io, and then makes the release public. The release notes come from `CHANGELOG.md`. `tools/release.sh check` refuses a tag that isn't on `main` or whose changelog isn't ready, before anything is built, and the build refuses a tag that doesn't match `Cargo.toml`'s version.

1. Open a PR titled `chore: release vX.Y.Z` (or `vX.Y.Z-rcN`) that sets `version` in `Cargo.toml` and refreshes `Cargo.lock` (`cargo update -p backpressure`), and merge it.
   - **Stable:** also move the `## [Unreleased]` entries under a new `## [X.Y.Z]` heading and leave `## [Unreleased]` empty. In the link definitions at the bottom, set `[unreleased]: https://github.com/joshuadavidthomas/backpressure/compare/vX.Y.Z...HEAD` and append `[X.Y.Z]: https://github.com/joshuadavidthomas/backpressure/releases/tag/vX.Y.Z` as the last line.
   - **Release candidate:** leave `CHANGELOG.md` alone; the rc's notes are the current `## [Unreleased]` section. An rc becomes a GitHub pre-release; `cargo install backpressure` never picks it unless asked.
2. Tag the merge commit on `main` with an annotated tag, `git tag -a vX.Y.Z -m vX.Y.Z`, and push it with `git push origin vX.Y.Z`.
3. Watch the `release` workflow. A failure before the crates.io step changes nothing public: delete the tag (and the draft release, if one was created), fix the problem, and tag again.
4. After a stable release, or a change to how releases are built or packaged, run the `self update` workflow (`gh workflow run selfupdate.yml -f from=vX.Y.Z`) with an older stable release as `from`. On every release target, `tools/selfupdate.sh` checks that the older release's `bp self update` installs the new release and keeps its language packs working.

`tools/release.sh notes vX.Y.Z` prints the notes a tag will get, so you can check them before tagging.

## Packaging bp

If you package `bp` for a distribution or another package manager, set `BP_SELF_UPDATE_DISABLED_MESSAGE` at build time to the instructions your users should follow to update it:

```bash
BP_SELF_UPDATE_DISABLED_MESSAGE='Update bp with `apt upgrade bp`.' cargo build --release
```

Such a `bp` never replaces itself: `bp self update` shows the message as written, followed by a reminder to run `bp lang update`, without going online, and `bp self check` shows the same when a newer release exists.

`BP_PACK_REF` does something else and doesn't disable self-update. It is the git ref of this repository that `bp lang add` and `bp lang update` fetch official packs from, and it decides whether the build is a release. Without it, `build.rs` uses the commit a crates.io package was published from, else the commit checked out in a git checkout, else `vX.Y.Z` for `Cargo.toml`'s version. A build is a release only when `BP_PACK_REF` is exactly `vX.Y.Z` for that version (as the release workflow sets it) or it comes from a clean crates.io package. Any other build, including one from a source archive without `BP_PACK_REF`, is a development build, which `bp self check` can't compare with releases. So when you build a release from source, also set `BP_PACK_REF=vX.Y.Z`: packs then come from the release's tag, and `bp self check` can tell users when a newer release exists.

## Swamp Extension

`integrations/swamp/` is the `@josh/backpressure` extension for [Swamp](https://github.com/swamp-club/swamp), versioned and published separately from `bp`. `just swamp` tests it against this checkout's `bp`.

Its documentation has two parts:

- `description` in `manifest.yaml` is the extension's page in the Swamp registry: what it does, how to install it, and a first example.
- `integrations/swamp/README.md` ships with the extension and is the full reference.

The Swamp CLI checks the package itself. Run these from `integrations/swamp/`, with `swamp repo init --tool none` once beforehand:

```bash
swamp extension fmt manifest.yaml --check
swamp extension quality manifest.yaml
swamp extension push manifest.yaml --dry-run
```

To release a change, set the same new version in `manifest.yaml` and `extensions/behaviors/backpressure.ts` (`swamp extension version --manifest manifest.yaml` prints the next one). After it merges, run `swamp extension push manifest.yaml` from `main`. A published version can't be replaced.
