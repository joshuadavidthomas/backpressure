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

- Added language packs for WGSL, GLSL, HLSL, and Slang.
- Added language packs for CUDA, Objective-C, Odin, Starlark, Luau, and Razor.
- Added Tree-sitter language injection support (`@injection.content`, `@injection.language`, and `#set! injection.language`) so embedded scripts are analyzed with their original file line numbers across `report`, `diff`, `explain`, `hotspots`, and duplicate detection.
- Added optional `[pack] requires` to pack manifests (pack format `2`) so `bp lang add` installs embedded-language packs alongside the host pack.
- Added language packs for Astro, HTML, Svelte, Templ, and Vue.
- Added `bp duplicates` to list repeated blocks, or with `--by file` the files they are in. `--json` has its own schema, version `1`.
- Added a `lines` row for function length to the `bp report` overview, and `lines` to `complexity` in its `--json`.
- Added `--all` to `bp report`, `bp duplicates`, and `bp hotspots` to show every row. A last line says how many rows there are when some are left out.

### Changed

- **Breaking:** `bp report --by dir`, `--by file`, and `--by function` replace `--dirs`, `--files`, and `--functions`.
- **Breaking:** `bp report --by range` replaces the bands of `--metric`. It covers every metric at once and takes the `--min-*` thresholds.
- **Breaking:** `bp report` options that do not apply to what it lists are now errors instead of being ignored, such as `--sort` without `--by` or `--min-nesting` with `--by dir`.
- `bp report` and `bp hotspots` tables now show the 10 worst rows by default. `bp report` showed all of them and `bp hotspots` showed 20. `--json` still has every row.
- `bp report --by file --min-lines N` now keeps files with a function at least `N` lines long, as the other thresholds do, instead of files that long.

### Removed

- **Breaking:** Removed `bp report --duplicates` and its alias `--dupes`, `--by-file`, `--dupe-sort`, `--snippet`, `--normalized`, and `--min-tokens`. Use `bp duplicates`, with `--by file` for `--by-file` and `--sort` for `--dupe-sort`.
- **Breaking:** Removed `bp report --metric`. Use `bp report --by range` for its bands and `bp report --by function --sort <METRIC>` for its worst functions. Its p75, p90, and p99 are gone: p50, p95, and the maximum in the overview already show how a metric is spread.
- **Breaking:** Removed `duplicates`, `duplicate_files`, and `metric` from `bp report --json`. Use `bp duplicates --json` for the first two.

### Fixed

- Fixed named `@function.name` captures so they always take precedence over an `<anonymous>` fallback on the same node.
- `bp self check` and `bp self update` now send `GITHUB_TOKEN` or `GH_TOKEN` to `api.github.com` (never to asset download redirects) and report GitHub API rate-limit errors with reset times and token guidance.
- `bp diff`, `bp hotspots`, and every `bp report` view now say when they skipped files because language packs are not installed and give the `bp lang add` command to run, as the `bp report` overview already did. `bp diff --json` and `bp hotspots --json` list the packs in `uninstalled_packs`, as `bp report --json` does.

## [0.1.0] - 2026-12-14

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

[unreleased]: https://github.com/joshuadavidthomas/backpressure/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v0.1.0
