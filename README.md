# backpressure (`bp`)

Fast, Tree-sitter-backed code complexity metrics for coding agents and developers.

Tests and type checkers tell a coding agent whether its code works, so it keeps iterating until everything passes. They do not flag a working change that adds deep nesting or sprawling conditionals. Usually you only spot that when you read the diff and ask the agent to simplify it.

`bp` gives agents a local structural feedback loop modeled on Boundary's [`baml codequality`](https://boundaryml.com/blog/teaching-agents-to-write-maintainable-code) (featured in [AI That Works #83: Agentic Backpressure at Scale](https://boundaryml.com/podcast/2026-12-01-agentic-backpressure-at-scale)), brought to any language with a [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) grammar. It computes per-function cognitive complexity, cyclomatic complexity, nesting depth, NPath complexity, exit count, and token-stream code duplication across 24 official language packs, so an agent can locate hotspots (`file:line`) and check complexity deltas and newly introduced duplicates on its own diffs as it works. `bp` always exits `0` when analysis succeeds; the numbers are advisory signals for deciding which functions to read.

<!-- [[[cog
# Sample output: `just cog` regenerates it, `just cog --check` verifies it.
# Runs the built `bp` on the frozen benchmark fixtures so the samples change only
# when metrics or rendering change.
import os
import subprocess

root = os.getcwd()
bp = os.path.join(root, "target", "debug", "bp")
packs = os.environ.get("BP_LANGS_DIR") or os.path.join(root, "target", "test-langs")
no_packs = os.path.join(root, "target", "cog", "no-packs")
os.makedirs(no_packs, exist_ok=True)

def sample(*args, langs=packs):
    env = dict(
        os.environ,
        BP_LANGS_DIR=langs,
        XDG_CONFIG_HOME=os.path.join(root, "target", "cog", "config"),
    )
    out = subprocess.run(
        [bp, *args, "--color", "never"],
        cwd=os.path.join(root, "benches", "fixtures", "tree"),
        env=env,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    cog.outl("```sh")
    cog.outl("$ bp " + " ".join(args))
    for line in out.splitlines():
        cog.outl(line.rstrip())
    cog.outl("```")

sample("report")
]]] -->
```sh
$ bp report
Overview
  functions   468
  files       14
  lines       10,699
  duplicates  21 clusters (330 lines, 3.1%)

  language    files  fns  lines
  Go          2      138  2,216
  Python      2      81   2,104
  Rust        3      117  2,147
  Swift       3      68   2,195
  TypeScript  4      64   2,037

Complexity
              total  avg      max         worst
  cognitive   1,592  3.4      124         search   typescript/hono/trie-router-node.ts:84
  cyclomatic  1,546  3.3      37          execute  go/cobra/command.go:905
  nesting     -      1.0      7           search   typescript/hono/trie-router-node.ts:84
  npath       -      141,448  66,060,288  execute  go/cobra/command.go:905
  exits       746    1.6      16          execute  go/cobra/command.go:905

More detail: --files, --functions, --duplicates [PATHS...], --json, or bp diff [REF]
```
<!-- [[[end]]] -->

## Installation

### With a coding agent

Paste this into Claude Code, Codex, Cursor, Amp, or any other coding agent from your repository:

```text
Set up backpressure (bp) for me: read https://raw.githubusercontent.com/joshuadavidthomas/backpressure/main/SETUP.md and follow it.
```

Your agent follows [SETUP.md](SETUP.md) to build `bp` from source (using Rust, `git`, and a C compiler), install the language packs your repository uses, install the companion agent skill so coding agents know `bp` exists, and offer to add a reminder line to your `AGENTS.md` or `CLAUDE.md`, then shows the five most complex functions in your codebase. [SETUP.md](SETUP.md) also lists every file setup touches and how to undo it.

### Manual installation

`bp` builds from source and requires Rust Edition 2024 ([rust-toolchain.toml](rust-toolchain.toml) pins `1.99.1`), plus `git` and a C compiler (`cc`, `clang`, or `gcc`) on `PATH` for `bp lang add`.

```sh
cargo install --git https://github.com/joshuadavidthomas/backpressure
```

`bp` ships with no bundled grammars; languages are installed separately as [language packs](#language-packs). Install the packs for the languages you work in:

```sh
bp lang add rust typescript python
```

If you run `bp report` in a repository whose languages are not installed yet, it scans the directory and prints the `bp lang add` command for the file types it finds:

<!-- [[[cog sample("report", langs=no_packs) ]]] -->
```sh
$ bp report
No language packs installed for files found in this directory:
  typescript  4 files  (.ts)
  rust        3 files  (.rs)
  swift       3 files  (.swift)
  go          2 files  (.go)
  python      2 files  (.py)

Install with:
  bp lang add typescript rust swift go python
```
<!-- [[[end]]] -->

To let coding agents discover `bp`, install the embedded [companion skill](skills/backpressure/SKILL.md) (rerun `bp skill install` after upgrading `bp`):

```sh
bp skill install   # writes ~/.agents/skills/backpressure, plus Claude Code's skills directory when Claude Code is installed
bp skill status    # shows where it is installed and whether it is current
bp skill remove
```

Agents run `bp` after edits more reliably when your repository instructions name it explicitly. Add this line to your `AGENTS.md` or `CLAUDE.md`:

```markdown
Run `bp diff` after editing code. When a function's complexity jumps, simplify it or tell me why the increase is worth it. `bp --help` explains the metrics.
```

`bp --help` (or running `bp` with no arguments) carries the full triage workflow, metric definitions, and refactoring moves, so any agent with `bp` installed can read them directly.

## Usage

`bp` fits into a coding agent's edit loop, and you can run the same commands yourself:

1. Orient on a codebase or directory with `bp report` and `bp report --functions --top 20`.
2. Make edits, then run `bp diff` (or `bp diff --json`) to see whether complexity increased on the functions you touched.
3. Read high-scoring functions directly and simplify nesting or control flow where it makes the code clearer.

<!-- [[[cog sample("report", "--functions", "--top", "5") ]]] -->
```sh
$ bp report --functions --top 5
  cog  cyc  nest  npath       exits  lines  function          location
  124  34   7     103,062     1      143    search            typescript/hono/trie-router-node.ts:84
  60   37   3     66,060,288  16     141    execute           go/cobra/command.go:905
  53   26   5     10,240      1      67     defaultUsageFunc  go/cobra/command.go:1974
  40   21   4     1,071       3      69     _encode_files     python/requests/models.py:183
  37   19   4     160         3      77     prepare_body      python/requests/models.py:576
```
<!-- [[[end]]] -->

### Drill into files, functions, or duplicates

```sh
bp report --files
bp report --functions --top 20
bp report --functions src/metrics.rs --sort cognitive --top 10
bp report --duplicates --top 10
bp report --dupes --min-tokens 40 --min-lines 6
bp report --lang rust --exclude 'vendor/**' --exclude 'generated/**'
bp report -g 'src/**' --functions
```

`bp report` accepts one or more file or directory paths (defaulting to `.`), respects `.gitignore`, skips hidden directories, and filters files with ripgrep-style `-g`/`--glob` patterns (prefix with `!` to exclude). `--sort` accepts `cognitive` (default), `cyclomatic`, `nesting`, `npath`, `exits`, or `lines`. `--duplicates` (`--dupes`) lists repeated Tree-sitter leaf-token blocks across files (ignoring comments and whitespace), tunable with `--min-tokens` (default `35`) and `--min-lines` (default `4`). Every non-excluded file is analyzed equally—use `.bp.toml` `exclude`, `--exclude`, or `-g` to skip paths such as vendored, generated, or test files. `bp` analyzes files in parallel with a thread count chosen from your CPU cores; `-j N` (`--threads N`) sets it explicitly.

### Check complexity deltas and new duplicates against git

Compare your working tree (including untracked non-ignored files) against `HEAD` or another git ref to see per-function deltas for added, modified, and removed functions, plus duplicate clusters introduced in the diff (both repeated within changed files and copied from untouched repo files):

```sh
bp diff                  # working tree vs HEAD
bp diff main --top 20    # working tree vs main
bp diff main -- src      # only files under src/
bp diff --json           # structured JSON
```

### JSON and color output

Pass `--json` to `bp report` (with or without `--files`/`--functions`/`--duplicates`) or `bp diff` for structured output. ANSI color defaults to `auto` (disabled when piped or when `NO_COLOR` is set) and can be controlled with `--color auto|always|never`.

## Metrics

| Metric | Definition |
| --- | --- |
| `cognitive` | Sonar-style cognitive complexity: control-flow increments weighted by nesting depth, with `else if` chains counted flat and logical operator runs counted when the operator changes. |
| `cyclomatic` | Decision-point count starting at `1` per function (`1` plus branches, loops, cases, catches, and logical operators). |
| `nesting` | Maximum control-flow nesting depth inside a function. |
| `npath` | Acyclic execution path count using arbitrary-precision integers so path counts never overflow. |
| `exits` | Count of `return`, `throw`, `raise`, and similar exit statements (minimum `1` per function). |
| `duplicates` | Repeated maximal Tree-sitter leaf-token sequences (ignoring comments and whitespace) meeting `min_tokens` (default `35`) and `min_lines` (default `4`), summarized in the overview and expanded with `--duplicates` or `bp diff`. |

Parsers and state machines often score high even when written cleanly, and splitting straightforward linear code into tiny wrappers to lower a number usually hurts readability.

## Language packs

A **language pack** is a directory containing a `pack.toml` manifest, one or more Tree-sitter `.scm` query files, and a compiled grammar shared library (`.dylib`, `.so`, or `.dll`). Keeping grammars in external packs keeps the `bp` binary small and keeps normal analysis runs local and read-only (`git` fetches and C compilation happen only during `bp lang add` and `bp lang update`).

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

Install official packs by name, a local pack directory with `--path`, or a third-party pack from a git repository with `--git`. Multiple packs install in parallel and skip rebuilding when the installed pack already matches the manifest:

```sh
bp lang list --available
bp lang add rust typescript python
bp lang add --path ./langs/rust
bp lang add --reinstall rust
bp lang add --git https://github.com/user/bp-pack-example

bp lang list
bp lang update          # refresh installed packs against their sources
bp lang remove python
bp lang cache prune     # remove stale cached grammar checkouts
bp lang cache clean     # clear the entire git grammar cache
```

### Authoring and submitting a pack

To create your own pack, scaffold a starter `pack.toml` and `.scm` query, edit them to point at a Tree-sitter grammar repository and capture control-flow nodes, and test locally:

```sh
bp lang init ./my-lang
bp lang add --path ./my-lang
```

See [src/query.rs](src/query.rs) for the capture vocabulary (`@function`, `@branch`, `@branch.elif`, `@loop`, `@switch`, `@logical`, `@exit`, and more) and [langs/exact/](langs/exact/) for a pack containing two languages (`contract.scm` and `forma.scm`). You can share a custom pack from any git repository and install it with `bp lang add --git <url>` without adding it to the official catalog.

To submit a pack to the official catalog, open a pull request adding `langs/<name>/pack.toml` (pinned to a tag or commit SHA whose upstream grammar repo commits `src/parser.c`), `langs/<name>/<name>.scm`, and an entry in [langs/catalog.toml](langs/catalog.toml), then run `just check` to compile and validate all catalog packs. See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup (`just`, `devenv`) and pack conventions.

## Configuration

Add a `.bp.toml` in your repository or `~/.config/backpressure/config.toml` globally to exclude paths or configure standalone Tree-sitter languages without installing a pack.

To keep code that is not yours out of `bp report` and `bp diff`, such as vendored, generated, or fixture files, list it under top-level `exclude` (place `exclude` above any `[languages.*]` table). Patterns use `.gitignore` syntax relative to the config file's directory, and a path passed on the command line is analyzed even when a pattern excludes it:

```toml
exclude = ["vendor/", "src/generated/**"]

[duplicates]
min_tokens = 35       # minimum Tree-sitter leaf tokens per duplicate block
min_lines = 4         # minimum line span per duplicate block
min_occurrences = 2   # minimum copies to form a cluster
```

To define a standalone Tree-sitter language or override an installed pack's query:

```toml
[languages.mylang]
name = "MyLang"
extensions = ["mlg"]
aliases = ["ml"]                                            # optional; extra names accepted by --lang
grammar = "../tree-sitter-mylang/libtree-sitter-mylang.dylib"
symbol = "tree_sitter_mylang"                               # optional; defaults to tree_sitter_<key>
query = "../tree-sitter-mylang/queries/backpressure.scm"
```

Relative `grammar` and `query` paths resolve against the config file's directory. Omit `grammar` to override only the `.scm` query for an already-installed pack. Inspect active languages loaded from packs and config files with:

```sh
bp lang list --active
bp lang list --active --config .bp.toml
```

### Precedence

Config layers load in order; later layers override earlier language definitions, while `exclude` patterns accumulate across every loaded layer (including `--config <FILE>`):

1. Installed language packs (`$XDG_DATA_HOME/backpressure/langs`, or `BP_LANGS_DIR`)
2. User config (`$XDG_CONFIG_HOME/backpressure/config.toml`, or `~/.config/backpressure/config.toml`)
3. Nearest `.bp.toml` walking upward from the scanned path
4. Explicit `--config <FILE>`

### Environment variables

| Variable | Purpose |
| --- | --- |
| `BP_LANGS_DIR` | Installed language packs directory (default: `$XDG_DATA_HOME/backpressure/langs` or `~/.local/share/backpressure/langs`). |
| `BP_CACHE_DIR` | Git grammar cache directory (default: `$XDG_CACHE_HOME/backpressure` or `~/.cache/backpressure`). |
| `BP_LANG_REGISTRY` | Overrides the official pack catalog with a custom git URL or local directory path. |
| `CC` | C compiler used to build grammars (fallback order: `cc`, `clang`, `gcc`). |
| `NO_COLOR` | Disables ANSI color output when set to a non-empty value (`--color` overrides). |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup (`devenv`, `just check`, `prek`) and pack authoring, and [ROADMAP.md](ROADMAP.md) for planned work.

## License

[MIT](LICENSE)
