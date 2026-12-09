# Roadmap

`backpressure` (`bp`) aims to stay small, fast, and faithful to Boundary's `baml codequality` philosophy: directional complexity backpressure for coding agents, never a bloated linter or dashboard.

## Shipped

### Core Engine & Built-in Languages
- [x] Single-pass, grammar-agnostic CST metric engine (`cognitive`, `cyclomatic`, `nesting`, `BigUint` `npath`, `exits`, `lines`, `tests`).
- [x] Built-in Tree-sitter grammars and `.scm` queries for **Rust**, **TypeScript/TSX**, **JavaScript**, **Python**, **Go**, and **Swift**.
- [x] Parallel file discovery (`ignore` + `ThreadBatch`) with `-g`/`--glob` and `--exclude` overrides, raw byte parsing (`bstr`), and colored `tabwriter` / `--json` output.
- [x] Progressive-disclosure CLI: compact default overview, `--files`, `--functions`, `--sort`, `--top`, `--lang`, `--include-tests`, `--list-languages`.

### Workflow & Extensibility
- [x] Git diff mode (`bp --diff [REF]`) reporting per-function before/after deltas for added, modified, and removed functions.
- [x] Dynamic language plugins via layered `.bp.toml` / `~/.config/backpressure/config.toml` (`libloading` shared library + `.scm` query), verified on external grammars (see `examples/exact/`).
- [x] Companion coding-agent skill in `skills/backpressure/SKILL.md`.

### Quality & Performance Infrastructure
- [x] `divan` benchmark suite (`benches/pipeline.rs`, `benches/walk.rs`) with allocation profiling and CodSpeed CI tracking.
- [x] Property tests (`proptest` invariants in `tests/properties.rs`) covering arbitrary bytes, closed-form complexity scaling across `u64` NPath overflow, and determinism.
- [x] `devenv` developer shell, strict Clippy + `ast-grep-rules` + `zizmor` + `jactionlint` hooks.

## Up Next

### Language Packs (All-Packs Architecture)
- [ ] Replace baked-in grammars with a uniform **language pack** system (`pack.toml` + `metrics.scm` + Tree-sitter shared library) so `bp` ships as a tiny, language-neutral binary and every language is first-class.
- [ ] Scan-and-suggest first-run UX: detect unconfigured extensions in the target repo and suggest the exact install command (e.g. `bp pack add rust typescript`) without surprise network calls.
- [ ] `bp pack` management commands (`add`, `list`, `remove`, `update`, `init`) supporting prebuilt per-target binaries, local `cc` compilation fallback from a grammar repo, and local `.bp.toml` overrides (keeping dev-only grammars for offline tests/benchmarks).

### Packaging & `v0.1.0` Release
- [ ] Cross-platform standalone binary builds (`linux x86_64/aarch64`, `macos x86_64/aarch64`, `windows x86_64`) with SHA256 checksums and GitHub attestations.
- [ ] Automated release workflow (`build.yml` + `release.yml`), `CHANGELOG.md`, and distribution channels (GitHub Releases, crates.io, Homebrew / Nix package).

### Evaluation & Optional Guardrails
- [ ] Side-by-side coding-agent evals comparing skill alone vs. skill + `bp` to tune default output and `SKILL.md` guidance.
- [ ] Strictly opt-in baseline / ratchet mode (`--baseline`) if teams want regression tracking in CI while keeping default `bp` advisory (exit `0`).

## Deliberate Non-Goals
- **No qualitative idiom/pattern bans** — use `ast-grep`, Clippy, Ruff, or Biome for style and safety rules.
- **No opaque composite scores** (Halstead, Maintainability Index) that agents cannot act on.
- **No embedded scripting runtime** (Lua/Wasm) for custom rules — external languages plug in declaratively via Tree-sitter `.dylib`/`.so` + `.scm`.
