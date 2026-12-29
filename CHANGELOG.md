# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project attempts to adhere to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!--
## [${version}]
### Added - for new features
### Changed - for changes in existing functionality
### Deprecated - for soon-to-be removed features
### Removed - for now removed features
### Fixed - for any bug fixes
### Security - in case of vulnerabilities
[${version}]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v${version}
-->

## [Unreleased]

### Added

- Added language pack for Blood (`blood`).
- Added `@role.marker` and `(#set! role.wrap "true")` (pack format `4`) so queries can wrap a role around another construct on the same CST node and pin its keyword/operator marker for `bp explain` and duplication.

### Fixed

- Fixed expression-bodied functions whose body is a control-flow construct (such as `fn f(a) = if a { return }`) dropping their implicit fall-through exit.
- Fixed Rust `let` chains whose trailing operand is an `if` expression losing its branch or mislabeling the `&&` contributor, and whitespace-only `@function.name` captures producing blank function names.

## [0.3.0]

### Added

- Added language packs for Godot (`gdscript`, `gdshader`), PowerShell, and R.
- Added the `@block` capture (pack format `3`) for nesting blocks that do not trap `return`.
- Added `BP_SELF_UPDATE_DISABLED_MESSAGE` so packagers can show custom update instructions in `bp self update`.

### Changed

- `bp self check` and `bp self update` now leave `cargo`, `mise`, and package-manager installs alone and print that tool's update command followed by `bp lang update`.
- Standardized `@exit` across packs on exit keywords, statements, and unqualified never-returning built-ins (dropping Odin `or_return` and qualified OCaml calls).
- Removed Odin `or_else` from logical-OR scoring to match other value fallbacks (`??`, `orelse`).
- Added Haskell list comprehensions, Zig `test` blocks, and module/package/class-scope bound closures (Go, Templ, Kotlin, Swift, Python, Rust) to reported metrics.

### Fixed

- `bp self update` and `bp self check` now detect `cargo` (any root) and `mise` installs, handle missing platform archives, and explain read-only directories.
- Trailing comments no longer add an extra exit, and Rust `///` doc comments no longer count the following line.
- Fixed guarded wildcard arms being treated as default across 8 packs, and allowed braceless `else` / Zig `catch` wrappers to score both roles.
- Fixed bodyless declarations counted as functions and missed executable definitions (constructors, `deinit`, operators, pointer/ref returns, JS/TS `function*`, and Julia `where` forms), plus body-bearing property accessors in C#, Razor, Kotlin, and Swift.
- Fixed language scoring bugs in Ruby (`case`/`in`, arrow lambdas, nonlocal block returns), OCaml/Zig (`try`/`catch` scoping, named lambdas), Lua/Luau (multi-assignment names), Elixir (`with` NPath, keyword `else`), and missing conditionals/targeted jumps across 12 packs.
- `bp explain` now preserves source keywords for exits, Python/Starlark `if`, Luau `and`/`or`, `repeat`, `elseif`, and Elixir `with`.
- Starlark now recognizes `.bazel` files; HTML/Astro handle unquoted `<script>` attributes (`type=application/json`, `lang=ts`) consistently.
- Trimmed whitespace from captured function names (fixing BAML leading spaces).

## [0.2.1]

### Added

- `bp lang add` falls back to `zig cc` when no other C compiler is found, and CC may now include arguments, such as `CC="zig cc"`.

### Fixed

- `bp lang add` now compiles grammars with the first C compiler that builds for bp's architecture, so packs load on Windows arm64, where an x86_64 `cc` comes first on PATH.

## [0.2.0]

### Added

- Added language packs for Astro, CUDA, GLSL, HLSL, HTML, Luau, Objective-C, Odin, Razor, Slang, Starlark, Svelte, Templ, Vue, and WGSL.
- Added analysis of code embedded in other languages, such as scripts in Svelte and Vue components, using Tree-sitter language injections.
- Added `requires` to pack manifests (pack format `2`) so `bp lang add` also installs the packs a language embeds.
- Added `bp duplicates` to list repeated code by block or by file.
- Added `bp report --by range` to count the functions in each range of every metric.
- Added a `lines` row for function length to the `bp report` overview.
- Added `--all` to `bp report`, `bp duplicates`, and `bp hotspots` to show every row.
- Added the release tag or commit each official pack was installed from to `bp lang list`, such as `catalog:rust@v0.1.1`.

### Changed

- **Breaking:** `bp report --by dir`, `--by file`, and `--by function` replace `--dirs`, `--files`, and `--functions`.
- **Breaking:** `bp report` now rejects options that do not apply to the chosen view instead of ignoring them.
- `bp report` and `bp hotspots` tables now show 10 rows by default. `--json` still has every row.
- `bp report --by file --min-lines N` now matches files with a function that long, not files that long.

### Removed

- **Breaking:** Removed `bp report --duplicates` and the other duplicate options. Use `bp duplicates`, with `--by file` for `--by-file` and `--sort` for `--dupe-sort`.
- **Breaking:** Removed `bp report --metric`, including its p75, p90, and p99. Use `--by range` for its bands and `--by function --sort <METRIC>` for its worst functions.
- **Breaking:** Removed `duplicates`, `duplicate_files`, and `metric` from `bp report --json`.

### Fixed

- Fixed named functions showing as `<anonymous>` when a query matched both.
- `bp self check` and `bp self update` now use `GITHUB_TOKEN` or `GH_TOKEN`, and explain GitHub rate-limit errors.
- `bp diff`, `bp hotspots`, and every `bp report` view now name missing language packs, as the `bp report` overview already did.

## [0.1.0]

Initial release! 🎉

### Added

- Added `bp`, a CLI that reports code complexity and duplication for any language with a Tree-sitter grammar.
- Added five per-function metrics: `cognitive`, `cyclomatic`, `nesting`, `npath`, and `exits`.
- Added `bp report` for an overview of a codebase, with views per directory, file, function, metric, or duplicate cluster.
- Added `bp diff` to show how changed functions' complexity moved and which duplicates a change added, against a ref, a `BASE..HEAD` range, or a `BASE...HEAD` merge base.
- Added `bp explain` to show which lines drive a function's score.
- Added `bp hotspots` to rank files by git churn times their highest cognitive complexity.
- Added duplicate detection over Tree-sitter tokens. `--normalized` also matches copies that differ only in names or literal values.
- Added `--json` output to `report`, `diff`, `explain`, and `hotspots`.
- Added language packs, installed with `bp lang add` from the official catalog, a local directory, or a git repository. Grammars are compiled locally on install.
- Official packs installed by `bp lang add` and `bp lang update` come from the release or commit `bp` was built from, so they always match the `bp` installing them. `bp --version` names the commit when it is not a release.
- Added a `format` field to language pack manifests. `bp` refuses a pack written for a newer format than it understands, and a query that uses a capture name outside its vocabulary.
- Added 24 official language packs: Bash, BAML, C, C++, C#, Dart, Elixir, Exact, Go, Haskell, Java, JavaScript, Julia, Kotlin, Lua, OCaml, PHP, Python, Ruby, Rust, Scala, Swift, TypeScript, and Zig.
- Added `.bp.toml` and user-level config for excluding paths, tuning duplicate detection, and defining languages without a pack.
- Added a companion agent skill, installed with `bp skill install`.
- Added `bp self check` and `bp self update` to check for and install the latest release of a prebuilt `bp`, then update installed language packs to match. `bp` never checks for updates on its own.
- Added prebuilt binaries for Linux, macOS, and Windows on x86_64 and arm64, on GitHub Releases with build attestations, and the `backpressure` crate on crates.io.

### New Contributors

- Josh Thomas <josh@joshthomas.dev> (maintainer)
- Han Ming ([@hanming5](https://github.com/hanming5)), thanks for [#53](https://github.com/joshuadavidthomas/backpressure/pull/53)!

[unreleased]: https://github.com/joshuadavidthomas/backpressure/compare/v0.3.0...HEAD
[0.1.0]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v0.1.0
[0.2.0]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v0.2.0
[0.2.1]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v0.2.1
[0.3.0]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v0.3.0
