---
name: backpressure
description: Complexity and duplication backpressure via bp. Use when auditing hotspots, refactoring tangled or copy-pasted code, or checking complexity and duplication deltas on edits.
---

# Backpressure (`bp`)

`bp --help` holds the triage workflow, metric definitions, and refactoring moves. Run it and follow it.

Done when every audited hotspot or duplicate cluster has been read directly and, after edits, `bp diff` leaves no unaddressed sharp complexity jumps or newly introduced copy-paste blocks (each either simplified/consolidated or surfaced to the user with the tradeoff).
