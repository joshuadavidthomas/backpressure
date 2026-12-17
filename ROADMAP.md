# Roadmap

`backpressure` (`bp`) aims to stay small, fast, and faithful to Boundary's `baml codequality` philosophy: directional complexity backpressure for coding agents, never a bloated linter or dashboard.

## Shipped

### Core Engine & Language Packs
- [x] Single-pass, grammar-agnostic CST metric engine (`cognitive`, `cyclomatic`, `nesting`, `BigUint` `npath`, `exits`, `lines`) and Tree-sitter leaf-token duplication detection, both repository-wide and for the duplicates a change introduces, with enclosing functions, previews, per-file roll-ups, and optional matching of renamed copies.
- [x] All-packs architecture (`pack.toml` + `.scm` + Tree-sitter shared library with lazy loading & ABI validation): zero baked-in grammars in the `bp` binary, first-party packs under `langs/`, `bp lang add|list|remove|update|init|cache`, and scan-and-suggest first-run UX.
- [x] Resilient pack storage & caching: per-pack/per-repo advisory locks, atomic installs with content-keyed `lib/<hash>/` paths, versioned `installed.toml` receipts, sanitized `git` invocations, and two-tier `git-v0` grammar cache (`bp lang cache clean|prune`).
- [x] Parallel file discovery (`ignore` + `ThreadBatch`) with glob and exclude overrides, raw byte parsing (`bstr`), and colored `tabwriter` / `--json` output.
- [x] One analysis command per question (`bp report`, `bp duplicates`, `bp hotspots`, `bp explain`, `bp diff`): a compact `bp report` overview drills down to directories, files, or functions with `--by`, or counts functions per range of each metric, tables show the 10 worst rows unless asked for more, and help explains every command and its output.
- [x] Tree-sitter language injections (`@injection.content` / `@injection.language` and pack `requires` dependencies) for embedded scripts in component and markup files, preserving original file line numbers across metrics, `explain`, `diff`, and duplication.

### Workflow & Extensibility
- [x] Git diff mode (`bp diff`) reporting per-function before/after deltas for added, changed, and removed functions plus newly introduced duplicate clusters, for uncommitted work or commit ranges.
- [x] Churn-weighted hotspots (`bp hotspots`) ranking files by recent commit count times their worst function's cognitive complexity.
- [x] Line-by-line attribution (`bp explain`) of each function's cognitive and cyclomatic complexity, nesting, and exits.
- [x] Dynamic language plugins via layered `.bp.toml` / `~/.config/backpressure/config.toml` (`libloading` shared library + `.scm` query), verified on external grammars (`langs/exact/`).
- [x] Companion coding-agent skill in `skills/backpressure/SKILL.md`.

### Quality & Performance Infrastructure
- [x] `divan` benchmark suite (`benches/pipeline.rs`, `benches/walk.rs`) with allocation profiling and CodSpeed CI tracking.
- [x] Property tests (`proptest` invariants in `tests/properties.rs`) covering arbitrary bytes, closed-form complexity scaling across `u64` NPath overflow, and determinism.
- [x] `devenv` developer shell, strict Clippy + `ast-grep-rules` + `zizmor` + `jactionlint` hooks.

## Up Next

### Evaluation & Optional Guardrails
- [ ] Side-by-side coding-agent evals comparing skill alone vs. skill + `bp` to tune default output and `SKILL.md` guidance.
- [ ] Strictly opt-in baseline / ratchet mode (`--baseline`) if teams want regression tracking in CI while keeping `bp report` and `bp diff` advisory (exit `0`).

### Packaging & `v0.1.0` Release
- [x] Cross-platform standalone binaries (Linux, macOS, and Windows on x86_64 and aarch64) with GitHub attestations.
- [x] Automated release workflow (`build.yml` + `release.yml`) publishing to GitHub Releases and crates.io, with release notes from `CHANGELOG.md`.
- [ ] Homebrew / Nix package.

## Deferred
- [ ] Publish prebuilt per-target Tree-sitter shared libraries with checksum verification so `bp lang add` works without a local C compiler (`cc`) — deferred until there is clear demand for `cc`-free installs; local `cc` compilation with the `git-v0` cache avoids maintaining a cross-platform native grammar distribution pipeline.

## Deliberate Non-Goals
- **No qualitative idiom/pattern bans** — use `ast-grep`, Clippy, Ruff, or Biome for style and safety rules.
- **No opaque composite scores** (Halstead, Maintainability Index) that agents cannot act on.
- **No embedded scripting runtime** (Lua/Wasm) for custom rules — external languages plug in declaratively via Tree-sitter `.dylib`/`.so` + `.scm`.
