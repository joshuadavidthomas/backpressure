---
name: backpressure
description: Complexity backpressure via bp. Use when auditing hotspots, refactoring tangled functions, or checking complexity deltas on edits.
---

# Backpressure (`bp`)

`bp --help` holds the triage workflow, metric definitions, and refactoring moves. Run it and follow it.

Done when every audited hotspot has been read directly and, after edits, `bp --diff` leaves no unaddressed sharp complexity jumps (each either simplified or surfaced to the user with the tradeoff).
