---
name: backpressure
description: Use the `bp` (backpressure) CLI for directional code quality metrics (cognitive, cyclomatic, nesting, NPath, exits) while writing, refactoring, or optimizing code across languages.
---

# Backpressure (`bp`)

Use `bp` as continuous, advisory complexity backpressure while editing and refactoring code.

## Commands

- **Orient / find refactoring hotspots first** (minimal tokens):
  ```sh
  bp
  bp --functions --top 20
  bp --functions path/to/file.rs
  ```
- **Check your own edits as you go** (per-function before/after deltas against git):
  ```sh
  bp --diff                # working tree vs HEAD
  bp --diff main           # working tree vs main
  bp --diff --top 15       # top 15 complexity changes
  bp --diff --json         # structured JSON
  ```
- **Language packs** (every language is installed as a pack, or overridden via `.bp.toml`):
  ```sh
  bp lang list --available
  bp lang add rust typescript python
  bp --list-languages
  ```

## Style Guidelines (Directional)

Pair `bp` with these habits as you write and refactor code:

1. **Prefer early returns and guard clauses** over nested `if / else` pyramids. Fail fast at the top of a function so the happy path stays flat.
2. **Prefer exhaustive `match` / `switch` over stringly-typed dispatch** and open fallback chains. Model domain states with enums, unions, or structs rather than booleans and magic strings.
3. **Prefer declarative pipelines (`filter` / `map` / iterators)** over nested mutable loops with branching flags when idiomatic and clear.
4. **Keep branching shallow:** when a function grows high cognitive complexity or nesting depth (`>= 4`), look for a cohesive sub-operation or data transformation to extract—not arbitrary line splits.
5. **Check optimizations against maintainability:** after a performance optimization or feature addition, run `bp --diff`. If complexity jumped sharply for a modest gain, either simplify the approach or explicitly surface the tradeoff to the user.

## Do Not Hill-Climb the Score

- `bp` metrics are **directional signals, not hard gates**.
- Lowering cognitive complexity naturally increases function count and exit count. Do **not** shatter clear, linear code into tiny 3-line wrapper functions just to drive a number toward zero.
- Inherently algorithmic code (parsers, state machines, layout engines) can legitimately have higher complexity—read the code and judge clarity directly.
