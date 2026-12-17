---
name: backpressure
description: Complexity and duplication backpressure via `bp`. Use on any non-trivial implementation, feature extension, or refactor to keep branching and nesting shallow and copy-paste out.
---

# Backpressure (`bp`)

Run `bp --help` for the workflow, metrics, and refactoring moves, and follow it.

Done when every flagged function or duplicate cluster has been read directly and, after edits, `bp diff` leaves no unaddressed sharp complexity jumps or newly introduced copy-paste blocks (each either simplified/consolidated or surfaced to the user with the tradeoff).
