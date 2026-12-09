# backpressure (`bp`)

Anti-slop backpressure for coding agents: a fast, single-binary, Tree-sitter-powered multi-language port of Boundary's `baml codequality` in Rust.

`bp` turns subjective code quality vibes into cheap, directional complexity metrics (`cognitive`, `cyclomatic`, `nesting`, `npath`, `exits`) so AI agents can check their own work as they go and jump straight to the worst hotspots (`file:line`).

## Built-in Languages

- Rust (`.rs`)
- TypeScript / TSX (`.ts`, `.tsx`, `.mts`, `.cts`)
- JavaScript / JSX (`.js`, `.jsx`, `.mjs`, `.cjs`)
- Python (`.py`, `.pyi`)
- Go (`.go`)
- Swift (`.swift`)

## Pluggable External Languages (`.bp.toml`)

Any language with a Tree-sitter grammar can be added without modifying or recompiling `bp`. Provide a compiled Tree-sitter shared library (`.dylib` / `.so` / `.dll`) and a declarative `.scm` query mapping grammar nodes to `bp`'s metric roles:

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

See [examples/exact/bp.toml](examples/exact/bp.toml), [examples/exact/contract.scm](examples/exact/contract.scm), and [examples/exact/forma.scm](examples/exact/forma.scm) for working Exact Contract + Forma plugins. You can also omit `grammar` to override a built-in language's `.scm` query.

Config precedence (later overrides earlier):
1. Built-in languages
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

# Inspect active built-in and plugin languages
bp --list-languages
bp --config examples/exact/bp.toml --list-languages
```

## Companion Agent Skill

A ready-to-use agent skill lives in [skills/backpressure/SKILL.md](skills/backpressure/SKILL.md).

`bp` is **advisory by design** and exits `0` on successful analysis. Treat the scores as directional signals, not targets to hill-climb.
