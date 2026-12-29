# backpressure (`bp`)

Fast, Tree-sitter-backed code complexity metrics for coding agents and developers.

Paste this into Claude Code, Codex, Cursor, Amp, or any other coding agent from your repository:

```text
Set up backpressure (bp) for me: read https://raw.githubusercontent.com/joshuadavidthomas/backpressure/main/SETUP.md and follow it.
```

Tests and type checkers tell a coding agent whether its code works, so it keeps iterating until everything passes. They do not flag a working change that adds deep nesting or sprawling conditionals. Usually you only spot that when you read the diff and ask the agent to simplify it.

`bp` gives agents a local structural feedback loop modeled on Boundary's [`baml codequality`](https://boundaryml.com/blog/teaching-agents-to-write-maintainable-code) (featured in [AI That Works #83: Agentic Backpressure at Scale](https://boundaryml.com/podcast/2026-12-01-agentic-backpressure-at-scale)), brought to any language with a [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) grammar, so an agent can find complex and copy-pasted code and see what its own edits did to it while it works.

## What you get

- **A map of where complexity lives.** `bp report` scores every function on cognitive complexity, cyclomatic complexity, nesting depth, NPath complexity, and exit count, and lists the worst functions by `file:line`, or the worst directories or files. It can also count how many functions fall in each range of a metric, so you know how much there is to fix.
- **Why a function scores high.** `bp explain` attributes a function's score to the lines that drive it, so you know which branch or loop to untangle first.
- **Feedback on every edit.** `bp diff` shows which functions became more complex in your uncommitted work, a commit range, or everything a branch changed since it left `main`, so an agent catches a tangled change before you have to.
- **Complexity that keeps changing.** `bp hotspots` weights each file's complexity by how often git history shows it changing, so attention goes to tangled code that people keep touching.
- **Copy-paste detection.** `bp duplicates` finds code blocks repeated across files, ignoring comments and whitespace, and can also match copies that only renamed variables or changed literal values. `bp diff` flags the duplicates a change introduces, including code copied from files the change did not touch.
- **Any Tree-sitter language.** Official [language packs](#language-packs) cover mainstream and niche languages alike, and a pack for a new language is a manifest plus a `.scm` query over its Tree-sitter grammar.
- **Advice, not a gate.** `bp` exits `0` whenever analysis succeeds. The numbers tell you which functions to read, not what to change.
- **Updates when you ask.** `bp self update` replaces a prebuilt `bp` with the latest release and brings your language packs along. `bp` never checks for updates on its own.
- **Built for agents.** `bp --help` carries the triage workflow, metric definitions, and refactoring moves, and a companion skill tells agents to use it.

Here is `bp report` on a sample of open-source code:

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
  functions   491
  files       14
  lines       10,699
  duplicates  21 clusters (330 lines, 3.1%)

  language    files  fns  lines  avg cog  max cog  dup%
  Go          2      138  2,216  3.4      60       2.5%
  Python      2      81   2,104  4.3      40       0.9%
  Rust        3      117  2,147  1.8      17       3.5%
  Swift       3      91   2,195  3.6      37       8.2%
  TypeScript  4      64   2,037  4.5      124      0.0%

Complexity
              total  avg   p50  p95  max         worst
  cognitive   1,633  3.3   1    14   124         search      typescript/hono/trie-router-node.ts:84
  cyclomatic  1,609  3.3   2    10   37          execute     go/cobra/command.go:905
  nesting     -      1.0   1    3    7           search      typescript/hono/trie-router-node.ts:84
  npath       -      -     2    33   66,060,288  execute     go/cobra/command.go:905
  exits       794    1.6   1    4    16          execute     go/cobra/command.go:905
  lines       7,512  15.3  8    50   180         parseValue  swift/swift-argument-parser/ArgumentSet.swift:293

More detail: --by dir, --by file, --by function, --by range, bp duplicates, or bp hotspots
```
<!-- [[[end]]] -->

## Installation

The agent prompt above follows [SETUP.md](SETUP.md) to install `bp`, install the language packs your repository uses, install the companion agent skill so coding agents know `bp` exists, and offer to add a reminder line to your `AGENTS.md` or `CLAUDE.md`, then shows the five most complex functions in your codebase. [SETUP.md](SETUP.md) also lists every file setup touches and how to undo it.

To install by hand instead, download a prebuilt binary from [GitHub Releases](https://github.com/joshuadavidthomas/backpressure/releases/latest) for Linux, macOS, or Windows, on x86_64 or arm64. On Linux or macOS, this puts `bp` in `~/.local/bin`:

```sh
mkdir -p ~/.local/bin
curl -fsSL "https://github.com/joshuadavidthomas/backpressure/releases/latest/download/bp_$(uname -s | tr '[:upper:]' '[:lower:]')_$(uname -m | sed 's/x86_64/amd64/;s/aarch64/arm64/').tar.gz" | tar -xz -C ~/.local/bin bp
```

On Windows, download `bp_windows_amd64.zip` (or `bp_windows_arm64.zip`) from the release and put `bp.exe` in a directory on `PATH`. On macOS, an archive downloaded in a browser is quarantined; run `xattr -d com.apple.quarantine bp` on the extracted binary.

To update a prebuilt binary later, run `bp self update`: it installs the latest release and updates your language packs to match. `bp self check` only reports whether a newer release exists.

Or build it with Rust (see [rust-toolchain.toml](rust-toolchain.toml) for the pinned toolchain), from crates.io or from the latest source:

```sh
cargo install backpressure
cargo install --git https://github.com/joshuadavidthomas/backpressure
```

A `bp` installed with cargo updates with cargo too: rerun `cargo install backpressure`, then `bp lang update`.

However you install it, `bp lang add` needs `git` and a C compiler (`cc`, `clang`, or `gcc`) on `PATH`: it compiles each language's grammar.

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

## Quickstart

```sh
bp report                # where complexity concentrates
bp report --by function  # the most complex functions
bp duplicates            # code that is repeated
bp diff                  # what your uncommitted changes did
```

`bp --help` (or `bp` with no arguments) is the manual: the workflow, refactoring moves, and every command. `bp help <command>` covers each command's options, output, and examples.

## Metrics

| Metric | Definition |
| --- | --- |
| `cognitive` | Sonar-style cognitive complexity: control-flow increments weighted by nesting depth, with `else if` chains counted flat and logical operator runs counted when the operator changes. |
| `cyclomatic` | Decision-point count starting at `1` per function (`1` plus branches, loops, cases, catches, and logical operators). |
| `nesting` | Maximum control-flow nesting depth inside a function. |
| `npath` | Acyclic execution path count using arbitrary-precision integers so path counts never overflow. |
| `exits` | Count of `return`, `throw`, `raise`, and similar exit statements (minimum `1` per function). |
| `duplicates` | Repeated maximal Tree-sitter leaf-token sequences, ignoring comments and whitespace, of at least `min_tokens` tokens (default `35`) spanning at least `min_lines` lines (default `4`). |

Parsers and state machines often score high even when written cleanly, and splitting straightforward linear code into tiny wrappers to lower a number usually hurts readability.

## Language packs

A **language pack** is a directory containing a `pack.toml` manifest, one or more Tree-sitter `.scm` query files, and a compiled grammar shared library (`.dylib`, `.so`, or `.dll`). Keeping grammars in external packs keeps the `bp` binary small and keeps normal analysis runs local and read-only (`git` fetches and C compilation happen only during `bp lang add` and `bp lang update`).

### Official catalog

Official packs live under [langs/](langs/). `bp lang add` installs them from the same release or commit `bp` was built from, so they always match your `bp`. Run `bp lang list --available` to browse them from the CLI.

<!-- [[[cog
import glob
import tomllib

cog.outl("| Pack | Extensions |")
cog.outl("| --- | --- |")
for path in sorted(glob.glob(os.path.join(root, "langs", "*", "pack.toml"))):
    with open(path, "rb") as f:
        data = tomllib.load(f)
    name = data["pack"]["name"]
    langs = sorted(data["languages"].items(), key=lambda kv: kv[0] != name)
    exts = []
    for _, lang in langs:
        for ext in lang.get("extensions", []):
            if ext not in exts:
                exts.append(ext)
    ext_list = ", ".join(f"`.{ext}`" for ext in exts)
    cog.outl(f"| [`{name}`](langs/{name}/) | {ext_list} |")
]]] -->
| Pack | Extensions |
| --- | --- |
| [`astro`](langs/astro/) | `.astro` |
| [`baml`](langs/baml/) | `.baml` |
| [`bash`](langs/bash/) | `.sh`, `.bash` |
| [`blood`](langs/blood/) | `.blood` |
| [`c`](langs/c/) | `.c`, `.h` |
| [`cpp`](langs/cpp/) | `.cc`, `.cpp`, `.cxx`, `.hh`, `.hpp`, `.hxx` |
| [`csharp`](langs/csharp/) | `.cs` |
| [`cuda`](langs/cuda/) | `.cu`, `.cuh` |
| [`dart`](langs/dart/) | `.dart` |
| [`elixir`](langs/elixir/) | `.ex`, `.exs` |
| [`exact`](langs/exact/) | `.contract`, `.forma` |
| [`gdscript`](langs/gdscript/) | `.gd` |
| [`gdshader`](langs/gdshader/) | `.gdshader`, `.gdshaderinc` |
| [`glsl`](langs/glsl/) | `.glsl`, `.vert`, `.frag`, `.comp`, `.geom`, `.tesc`, `.tese` |
| [`go`](langs/go/) | `.go` |
| [`haskell`](langs/haskell/) | `.hs` |
| [`hlsl`](langs/hlsl/) | `.hlsl`, `.hlsli` |
| [`html`](langs/html/) | `.html`, `.htm` |
| [`java`](langs/java/) | `.java` |
| [`javascript`](langs/javascript/) | `.js`, `.jsx`, `.mjs`, `.cjs` |
| [`julia`](langs/julia/) | `.jl` |
| [`kotlin`](langs/kotlin/) | `.kt`, `.kts` |
| [`lua`](langs/lua/) | `.lua` |
| [`luau`](langs/luau/) | `.luau` |
| [`objc`](langs/objc/) | `.m`, `.mm` |
| [`ocaml`](langs/ocaml/) | `.ml` |
| [`odin`](langs/odin/) | `.odin` |
| [`php`](langs/php/) | `.php` |
| [`powershell`](langs/powershell/) | `.ps1`, `.psm1`, `.psd1` |
| [`python`](langs/python/) | `.py`, `.pyi` |
| [`r`](langs/r/) | `.r` |
| [`razor`](langs/razor/) | `.razor`, `.cshtml` |
| [`ruby`](langs/ruby/) | `.rb`, `.rake` |
| [`rust`](langs/rust/) | `.rs` |
| [`scala`](langs/scala/) | `.scala`, `.sc` |
| [`slang`](langs/slang/) | `.slang` |
| [`starlark`](langs/starlark/) | `.bazel`, `.bzl`, `.star` |
| [`svelte`](langs/svelte/) | `.svelte` |
| [`swift`](langs/swift/) | `.swift` |
| [`templ`](langs/templ/) | `.templ` |
| [`typescript`](langs/typescript/) | `.ts`, `.mts`, `.cts`, `.tsx` |
| [`vue`](langs/vue/) | `.vue` |
| [`wgsl`](langs/wgsl/) | `.wgsl`, `.wesl` |
| [`zig`](langs/zig/) | `.zig` |
<!-- [[[end]]] -->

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

`bp lang init --help` explains the manifest, including the pack `format` that tells bp which packs it can read, and lists the capture names a query can use. See [langs/exact/](langs/exact/) for a pack containing two languages (`contract.scm` and `forma.scm`). You can share a custom pack from any git repository and install it with `bp lang add --git <url>` without adding it to the official catalog.

To submit a pack to the official catalog, open a pull request adding `langs/<name>/pack.toml` (pinned to a tag or commit SHA whose upstream grammar repo commits `src/parser.c`) and `langs/<name>/<name>.scm`, then run `just check` to compile and validate all catalog packs. See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup (`just`, `devenv`) and pack conventions.

## Configuration

Add a `.bp.toml` in your repository or `~/.config/backpressure/config.toml` globally to exclude paths or configure standalone Tree-sitter languages without installing a pack.

To keep code that is not yours out of `bp report` and `bp diff`, such as vendored, generated, or fixture files, list it under top-level `exclude` (place `exclude` above any `[languages.*]` table). Patterns use `.gitignore` syntax relative to the config file's directory, and a path passed on the command line is analyzed even when a pattern excludes it:

```toml
exclude = ["vendor/", "src/generated/**"]

[duplicates]
min_tokens = 35       # minimum Tree-sitter leaf tokens per duplicate block
min_lines = 4         # minimum line span per duplicate block
min_occurrences = 2   # minimum copies to form a cluster
normalized = false    # also match copies of logic that differ only in names or values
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
| `BP_LANG_REGISTRY` | Installs official pack names from a custom git URL (at its default branch) or local directory instead. |
| `CC` | C compiler used to build grammars (fallback order: `cc`, `clang`, `gcc`). |
| `NO_COLOR` | Disables ANSI color output when set to a non-empty value (`--color` overrides). |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup (`devenv`, `just check`, `prek`) and pack authoring, and [ROADMAP.md](ROADMAP.md) for planned work.

## License

[MIT](LICENSE)
