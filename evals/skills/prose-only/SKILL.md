---
name: maintainability
description: Code maintainability and complexity discipline. Use when implementing branching logic, refactoring tangled functions, or reviewing edits for accidental complexity.
---

# Maintainability Discipline

Keep control flow shallow and readable while keeping behavior and tests intact. Judge clarity from the code itself: inherently algorithmic code (parsers, state machines, layout engines) legitimately has more branches, so leave it intact when it reads cleanly.

## Workflow

1. Review the functions you write or touch as you go, not only at the end. Identify hotspots with deep nesting, tangled conditionals, or mixed responsibilities.
2. Simplify accidental complexity using the moves below while keeping tests passing.
3. Before finishing, re-read every modified or newly written function, simplify unnecessary nesting or branching in new code and sharp complexity jumps in modified code, or note in your final response why the complexity is inherent.

## Refactoring moves

- Flatten nesting with guard clauses and early returns; multiple early exits are expected and healthy when they eliminate nested `else` blocks.
- Collapse branching state or stringly-typed flags into enums, discriminated unions, or structs with exhaustive `match`/`switch` dispatch.
- Use declarative pipelines (`filter`, `map`, iterators, comprehensions) for collection transforms instead of deeply nested accumulator loops.
- Extract a cohesive sub-operation when a function reaches deep nesting (4+ levels) or mixes distinct phases (parsing, validation, calculation, formatting); leave clear linear code inline rather than creating trivial one-line wrappers.
