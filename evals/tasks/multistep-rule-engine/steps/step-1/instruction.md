# Step 1: Core RBAC & Resource-Glob Policy Engine

Implement the v1 policy evaluator in `/app/src/engine.ts` so that `tsc --noEmit && node --test tests/v1.test.ts` passes.

## Requirements

- `matchResource(pattern, resource)` matches `/`-delimited path segments where `*` matches any single segment and `**` matches zero or more segments.
- `evaluate(rules, request)` checks every rule in order:
  - A rule matches when at least one role in `rule.roles` is `"*"` or in `request.roles`, at least one action in `rule.actions` is `"*"` or equals `request.action`, and at least one pattern in `rule.resources` matches `request.resource`.
  - Any matching `"deny"` rule overrides `"allow"` rules (returning the first matching deny rule ID).
  - Otherwise, if any `"allow"` rule matches, return allowed with the first matching allow rule ID.
  - Otherwise deny by default with `matchedRuleId: null`.

Do not modify `/app/tests/v1.test.ts`.
