---
name: maintainability
description: Code maintainability and complexity discipline. Use on any non-trivial implementation, feature extension, or refactor to keep branching and nesting shallow.
---

# Maintainability

Judge clarity from the code itself. Inherently algorithmic code (parsers, state machines, layout engines) legitimately has more branches and stays intact when it reads cleanly.

## Workflow

1. Inspect the functions you write or touch as you go, spotting deep nesting, tangled conditionals, or mixed responsibilities.
2. Simplify accidental complexity using the moves below while keeping tests passing.
3. Done when every newly written or modified function has been read directly and every remaining high-complexity function is either simplified or explained with its tradeoff.

## Refactoring moves

- Flatten nesting with guard clauses and early returns; higher exit counts are healthy when they remove nested `else` blocks.
- Collapse branching state or stringly-typed flags into enums, discriminated unions, or structs with exhaustive `match`/`switch` dispatch.
- Use declarative pipelines (`filter`, `map`, iterators, comprehensions) for collection transforms.
- Extract a cohesive sub-operation at nesting depth 4+ or when a function mixes distinct phases (parsing, validation, calculation, formatting); keep clear linear code inline.
- When identical setup or context blocks repeat across call sites, push that work into the callee or context manager instead of copying it at each site.
