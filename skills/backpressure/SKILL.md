---
name: backpressure
description: Complexity and duplication backpressure via bp. Use when auditing complex code, refactoring tangled or copy-pasted code, or checking complexity and duplication deltas on edits.
---

# Backpressure (`bp`)

Check as you go, not just at the end: run `bp diff` after each function or piece of a feature.

`bp --help` holds the triage workflow, metric definitions, and refactoring moves. Run it and follow it.

Done when every flagged function or duplicate cluster has been read directly and, after edits, `bp diff` leaves no unaddressed sharp complexity jumps or newly introduced copy-paste blocks (each either simplified/consolidated or surfaced to the user with the tradeoff).
