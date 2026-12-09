# backpressure (`bp`)

Anti-slop backpressure for coding agents: a fast, single-binary, Tree-sitter-powered multi-language port of Boundary's `baml codequality` in Rust.

`bp` turns subjective code quality vibes into cheap, directional complexity metrics (`cognitive`, `cyclomatic`, `nesting`, `npath`, `exits`) so AI agents can check their own work as they go and jump straight to the worst hotspots (`file:line`).

## Language Packs

`bp` ships with **zero baked-in grammars**—every language is a first-class **language pack** (`pack.toml` + `.scm` query + Tree-sitter shared library).

Run `bp` in any repository and it scans the directory and suggests the packs you need:

```sh
$ bp
No language packs installed for files found in this directory:
  rust        18 files  (.rs)
  typescript  12 files  (.ts, .tsx)

Install with:
  bp lang add rust typescript
```

Manage packs with `bp lang`:

```sh
# Browse the official pack catalog
bp lang list --available

# Install from the official catalog, a local directory, or a git URL (parallel + idempotent)
bp lang add rust typescript python
bp lang add ./langs/rust
bp lang add --reinstall rust
bp lang add https://github.com/user/bp-pack-ruby

# List, update, remove, or maintain the git grammar cache
bp lang list
bp lang update
bp lang remove python
bp lang cache prune
bp lang cache clean

# Opt-in auto-install during scans (or set `lang_downloads = "automatic"` / `BP_LANG_DOWNLOADS=auto`)
bp --auto-install
bp --offline

# Scaffold a new custom language pack (pack.toml + starter .scm)
bp lang init ./my-lang
```

Official packs live under [langs/](langs/) (`rust`, `typescript`, `javascript`, `python`, `go`, `swift`, `c`, `cpp`, `ruby`, `zig`, `java`) and install into `$XDG_DATA_HOME/backpressure/langs` (override with `BP_LANGS_DIR`).

## Project Overrides & Custom Grammars (`.bp.toml`)

Any language with a Tree-sitter shared library (`.dylib` / `.so` / `.dll`) can also be wired per-project in `.bp.toml` or globally in `~/.config/backpressure/config.toml`:

```toml
# .bp.toml (project root) or ~/.config/backpressure/config.toml
[languages.contract]
name = "Contract"
extensions = ["contract"]
aliases = ["exact"]
test_files = ["*.test.contract"]
grammar = "../tree-sitter-contract/libtree-sitter-contract.dylib"
symbol = "tree_sitter_contract" # optional; defaults to tree_sitter_<key>
query = "../tree-sitter-contract/queries/backpressure.scm"
```

See [examples/exact/bp.toml](examples/exact/bp.toml), [examples/exact/contract.scm](examples/exact/contract.scm), and [examples/exact/forma.scm](examples/exact/forma.scm) for working Exact Contract + Forma configs. You can also omit `grammar` to override an installed pack's `.scm` query.

Precedence (later overrides earlier):
1. Installed language packs (`BP_LANGS_DIR` or `$XDG_DATA_HOME/backpressure/langs`)
2. `$XDG_CONFIG_HOME/backpressure/config.toml` (or `~/.config/backpressure/config.toml`)
3. Nearest `.bp.toml` walking upward from the scanned path
4. `--config <FILE>`

## Usage

```sh
# Repo overview (compact, agent-friendly)
bp

# Drill down by file or function
bp --files
bp --functions
bp --functions src/metrics.rs --sort cognitive --top 20

# Filter with ripgrep-style globs or excludes
bp --exclude 'vendor/**' --exclude 'generated/**'
bp -g 'src/**' --functions

# Per-function before/after complexity deltas against git
bp --diff
bp --diff main --top 20
bp --diff --json

# Control ANSI color output (auto disables color when piped or NO_COLOR is set)
bp --color never

# Machine-readable JSON for agents
bp --json
bp --functions --json

# Inspect active languages loaded from installed packs and configs
bp --list-languages
bp --config examples/exact/bp.toml --list-languages
```

## Companion Agent Skill

A ready-to-use agent skill lives in [skills/backpressure/SKILL.md](skills/backpressure/SKILL.md).

`bp` is **advisory by design** and exits `0` on successful analysis. Treat the scores as directional signals, not targets to hill-climb.
