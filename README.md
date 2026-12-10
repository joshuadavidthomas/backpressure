# backpressure (`bp`)

Code complexity backpressure for coding agents and developers, modeled on Boundary's `baml codequality`. `bp` parses source files with [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) and reports per-function cognitive complexity, cyclomatic complexity, nesting depth, NPath complexity, and exit count so agents can inspect hotspots (`file:line`) and check complexity deltas on their own diffs as they work.

```sh
$ bp report
Overview
  functions   479
  files       23
  lines       10,762
  tests       30
  test lines  1,435

Complexity
              total  avg  max    worst
  cognitive   719    1.5  21     command_mode                 src/cli.rs:234
  cyclomatic  1,232  2.6  20     from_name                    src/query.rs:40
  nesting     -      0.6  4      render_available_pack_table  src/report.rs:262
  npath       -      7.8  1,728  rm_rf_inner                  src/fs.rs:305
  exits       607    1.3  9      rm_rf_inner                  src/fs.rs:305

More detail: --files, --functions [PATHS...], --json, or bp diff [REF]
```

## Installation

Building from source requires Rust Edition 2024 ([rust-toolchain.toml](rust-toolchain.toml) pins `1.99.1`). Installing language packs with `bp lang add` requires `git` and a C compiler (`cc`, `clang`, or `gcc`) on `PATH`.

```sh
cargo install --git https://github.com/joshuadavidthomas/backpressure
```

## Getting started

`bp` ships with no bundled grammars; languages are installed separately as [language packs](#language-packs). Start by installing the packs for the languages you work in:

```sh
bp lang add rust typescript python
```

If you run `bp report` in a repository whose languages are not installed yet, it scans the directory and prints the `bp lang add` command for the file types it finds:

```sh
$ bp report
No language packs installed for files found in this directory:
  rust        18 files  (.rs)
  typescript  12 files  (.ts, .tsx)

Install with:
  bp lang add rust typescript
```

Once your packs are installed, run `bp report` for a repository overview, `bp report --functions` to rank the worst functions, or `bp diff` to check your working-tree edits. Running `bp` with no arguments prints help.

```sh
$ bp report --functions --top 5
  cog  cyc  nest  npath  exits  lines  function               location
  21   15   3     33     2      51     command_mode           src/cli.rs:234
  15   11   2     216    3      41     collect                src/metrics.rs:667
  13   12   2     300    1      78     collect_changed_files  src/diff.rs:383
  13   14   2     12     1      71     execute_lang_command   src/main.rs:53
  13   13   3     22     2      47     record_match           src/query.rs:191
```

## Usage

### Drill into files or functions

```sh
bp report --files
bp report --functions --top 20
bp report --functions src/metrics.rs --sort cognitive --top 10
bp report --lang rust --exclude 'vendor/**' --exclude 'generated/**'
bp report -g 'src/**' --functions
```

`--sort` accepts `cognitive` (default), `cyclomatic`, `nesting`, `npath`, `exits`, or `lines`. Test functions are counted separately and excluded from complexity totals unless you pass `--include-tests`. `bp` analyzes files in parallel with a thread count chosen from your CPU cores; `-j N` (`--threads N`) sets it explicitly.

### Check complexity deltas against git

Compare your working tree against `HEAD` or another git ref to see per-function deltas for added, modified, and removed functions:

```sh
bp diff                  # working tree vs HEAD
bp diff main --top 20    # working tree vs main
bp diff main -- src      # only files under src/
bp diff --json           # structured JSON
```

### JSON and color output

Pass `--json` to `bp report` (with or without `--files`/`--functions`) or `bp diff` for structured output. ANSI color defaults to `auto` (disabled when piped or when `NO_COLOR` is set) and can be controlled with `--color auto|always|never`.

## Coding agents

`bp` gives coding agents cheap, directional feedback inside an edit loop:

1. Orient on a codebase or directory with `bp report` and `bp report --functions --top 20`.
2. Make edits, then run `bp diff` (or `bp diff --json`) to see whether complexity increased on the functions you touched.
3. Read high-scoring functions directly and simplify nesting or control flow where it makes the code clearer.

`bp --help` carries the full triage workflow, metric definitions, and refactoring moves so any agent with `bp` installed can discover them directly; a lightweight companion skill that points to `bp --help` lives in [skills/backpressure/SKILL.md](skills/backpressure/SKILL.md).

`bp` exits `0` whenever analysis succeeds. Metrics are advisory signals for deciding which functions to inspect; parsers and state machines often score high even when written cleanly, and splitting straightforward linear code into tiny wrappers to lower a number usually hurts readability.

## Language packs

A **language pack** is a directory containing a `pack.toml` manifest, one or more Tree-sitter `.scm` query files, and a compiled grammar shared library (`.dylib`, `.so`, or `.dll`). Keeping grammars in external packs keeps the `bp` binary small, lets every language use the same mechanism, and keeps normal analysis runs local and read-only (`git` fetches and C compilation happen only during `bp lang add` and `bp lang update`).

### Official catalog

All 24 official packs live under [langs/](langs/) and are indexed in [langs/catalog.toml](langs/catalog.toml). Run `bp lang list --available` to browse them from the CLI.

| Pack | Extensions |
| --- | --- |
| [`baml`](langs/baml/) | `.baml` |
| [`bash`](langs/bash/) | `.sh`, `.bash` |
| [`c`](langs/c/) | `.c`, `.h` |
| [`cpp`](langs/cpp/) | `.cc`, `.cpp`, `.cxx`, `.hh`, `.hpp`, `.hxx` |
| [`csharp`](langs/csharp/) | `.cs` |
| [`dart`](langs/dart/) | `.dart` |
| [`elixir`](langs/elixir/) | `.ex`, `.exs` |
| [`exact`](langs/exact/) | `.contract`, `.forma` |
| [`go`](langs/go/) | `.go` |
| [`haskell`](langs/haskell/) | `.hs` |
| [`java`](langs/java/) | `.java` |
| [`javascript`](langs/javascript/) | `.js`, `.jsx`, `.mjs`, `.cjs` |
| [`julia`](langs/julia/) | `.jl` |
| [`kotlin`](langs/kotlin/) | `.kt`, `.kts` |
| [`lua`](langs/lua/) | `.lua` |
| [`ocaml`](langs/ocaml/) | `.ml` |
| [`php`](langs/php/) | `.php` |
| [`python`](langs/python/) | `.py`, `.pyi` |
| [`ruby`](langs/ruby/) | `.rb`, `.rake` |
| [`rust`](langs/rust/) | `.rs` |
| [`scala`](langs/scala/) | `.scala`, `.sc` |
| [`swift`](langs/swift/) | `.swift` |
| [`typescript`](langs/typescript/) | `.ts`, `.mts`, `.cts`, `.tsx` |
| [`zig`](langs/zig/) | `.zig` |

### Managing packs

Install official packs by name, local pack directories by path, or third-party packs by git URL. Multiple targets install in parallel and skip rebuilding when the installed receipt already matches the manifest:

```sh
bp lang list --available
bp lang add rust typescript python
bp lang add ./langs/rust
bp lang add --reinstall rust
bp lang add https://github.com/user/bp-pack-example

bp lang list
bp lang update
bp lang remove python
bp lang cache prune
bp lang cache clean
```

### Authoring and submitting a pack

To create your own pack, scaffold a starter `pack.toml` and `.scm` query, edit them to point at a Tree-sitter grammar repository and capture control-flow nodes, and test locally:

```sh
bp lang init ./my-lang
bp lang add ./my-lang
```

See [src/query.rs](src/query.rs) for the capture vocabulary (`@function`, `@branch`, `@branch.elif`, `@loop`, `@switch`, `@logical`, `@exit`, and more) and [langs/exact/](langs/exact/) for a pack containing two languages (`contract.scm` and `forma.scm`). You can share a custom pack from any git repository and install it with `bp lang add <git-url>` without adding it to the official catalog.

To submit a pack to the official catalog, open a pull request adding `langs/<name>/pack.toml` (pinned to a tag or commit SHA with committed `src/parser.c`), `langs/<name>/<name>.scm`, and an entry in [langs/catalog.toml](langs/catalog.toml), then run `just check` to compile and validate all catalog packs. See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup and conventions.

## Configuration

For per-project overrides or standalone Tree-sitter shared libraries without installing a pack, add a `.bp.toml` in your repository or `~/.config/backpressure/config.toml` globally:

```toml
[languages.mylang]
name = "MyLang"
extensions = ["mlg"]
aliases = ["ml"]
test_files = ["*.test.mlg"]
grammar = "../tree-sitter-mylang/libtree-sitter-mylang.dylib"
symbol = "tree_sitter_mylang" # optional; defaults to tree_sitter_<key>
query = "../tree-sitter-mylang/queries/backpressure.scm"
```

Omit `grammar` to override only the `.scm` query for an already-installed pack. Inspect active languages loaded from packs and config files with:

```sh
bp lang list --active
bp lang list --active --config .bp.toml
```

To keep code that is not yours out of `bp report` and `bp diff`, such as vendored, generated, or fixture files, list it under `exclude`. Patterns use `.gitignore` syntax relative to the config file's directory, and every config layer's patterns apply. A path you pass on the command line is analyzed even when a pattern excludes it:

```toml
exclude = ["vendor/", "src/generated/**"]
```

### Precedence

Later sources override earlier language definitions:

1. Installed language packs (`$XDG_DATA_HOME/backpressure/langs`, or `BP_LANGS_DIR`)
2. User config (`$XDG_CONFIG_HOME/backpressure/config.toml`, or `~/.config/backpressure/config.toml`)
3. Nearest `.bp.toml` walking upward from the scanned path
4. Explicit `--config <FILE>`

### Environment variables

| Variable | Purpose |
| --- | --- |
| `BP_LANGS_DIR` | Installed language packs directory (default: `$XDG_DATA_HOME/backpressure/langs` or `~/.local/share/backpressure/langs`). |
| `BP_CACHE_DIR` | Git grammar cache directory (default: `$XDG_CACHE_HOME/backpressure` or `~/.cache/backpressure`). |
| `BP_LANG_REGISTRY` | Official pack registry git URL or local directory path. |
| `CC` | C compiler used to build grammars (fallback order: `cc`, `clang`, `gcc`). |
| `NO_COLOR` | Disables ANSI color output when set to a non-empty value (`--color` overrides). |

## Metrics

| Metric | Definition |
| --- | --- |
| `cognitive` | Sonar-style cognitive complexity: control-flow increments weighted by nesting depth, with `else if` chains counted flat and logical operator runs counted when the operator changes. |
| `cyclomatic` | Decision-point count starting at `1` per function (`1` plus branches, loops, cases, catches, and logical operators). |
| `nesting` | Maximum control-flow nesting depth inside a function. |
| `npath` | Acyclic execution path count using arbitrary-precision integers (`BigUint`). |
| `exits` | Count of `return`, `throw`, `raise`, and similar exit statements (minimum `1` per function). |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup (`devenv`, `just check`, `prek`) and pack authoring, and [ROADMAP.md](ROADMAP.md) for planned work.

## License

[MIT](LICENSE)
