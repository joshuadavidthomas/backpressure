# Step 3: Priority Tiers, Rate-Limit Quotas, and Static Conflict Detection

Extend the policy engine under `/app/src/` to support v3 features while keeping v1 and v2 tests passing. New v3 tests have been added in `/app/tests/v3.test.ts`.

## New Requirements

1. **Priority tiers (`rule.priority?: number`, default `0`)**:
   - Higher numeric `priority` takes precedence over lower priority regardless of effect (e.g. a priority `10` `"allow"` emergency override beats a priority `0` `"deny"`).
   - Among matched rules with the **same highest priority**, `"deny"` still overrides `"allow"` (first matching rule in order breaks ties within the same effect).
2. **Rate-limit quotas (`rule.rateLimit`, `QuotaTracker`, `evaluateWithQuota`)**:
   - `RateLimitConfig`: `{ maxRequests: number; windowSeconds: number }`.
   - `QuotaTracker`: tracks request timestamps (`nowSeconds`) per `(ruleId, principal)` using a sliding window (`t > nowSeconds - windowSeconds` counts against the bucket).
   - `evaluateWithQuota(rules, request, tracker, nowSeconds)`: evaluates rules as usual; if the winning rule is an `"allow"` with a `rateLimit`, checks and consumes one slot from `tracker`. If the bucket is exhausted, deny with `allowed: false`, `matchedRuleId: winningRule.id`, `rateLimited: true`, and a clear `reason`.
3. **Static conflict detection (`detectConflicts(rules)`)**:
   - Returns `RuleConflict[]` (`{ ruleA: string; ruleB: string; kind: "contradiction" | "shadowed" }`) for ordered pairs `(i < j)` of rules that share overlapping tenant scope (same tenant or either is global/`"*"`), overlapping roles (shared role or either has `"*"`), overlapping actions (shared action or either has `"*"`), and overlapping resources (either pattern matches the other or shares wildcard `"**"`):
     - `"contradiction"`: same priority, opposite effects (`allow` vs `deny`), neither has restricting conditions that keep them disjoint (for this check, assume overlapping conditions unless both have explicit `timeWindowUtc` or `ipCidrs` that are non-overlapping; unconditioned rules always overlap).
     - `"shadowed"`: `ruleA` has higher priority than `ruleB` (or equal priority with same effect) and `ruleA` has no `conditions`, making `ruleB` shadowed whenever `ruleA`'s roles/actions/resources are a superset of `ruleB`'s (wildcard `"*"`/`"**"` or every item of `ruleB` appears in `ruleA`).

Do not modify any files under `/app/tests/`. Verify with `tsc --noEmit && node --test tests/v1.test.ts tests/v2.test.ts tests/v3.test.ts`.
