# Step 2: Tenant Hierarchy, Network/Time Conditions, and Audit Trace

Extend `/app/src/engine.ts` (and any helper modules you add under `/app/src/`) to support v2 policy features while keeping all v1 tests passing. New v2 tests have been added in `/app/tests/v2.test.ts`.

## New Requirements

1. **Tenant scoping & hierarchy**:
   - `PolicyRule` accepts an optional `tenant?: string` (`"*"` or omitted means global/all tenants).
   - `AccessRequest` accepts optional `tenant?: string` and `tenantHierarchy?: Record<string, string>` mapping a child tenant to its parent tenant (e.g. `{ "team-a": "org-1", "org-1": "root" }`).
   - A tenant-scoped rule matches when `rule.tenant` equals `request.tenant` or any ancestor of `request.tenant` (guard against cycles in `tenantHierarchy`).
2. **Conditions (`rule.conditions`)**:
   - `ipCidrs?: string[]`: IPv4 CIDR allowlist (e.g. `"10.0.0.0/8"`, `"192.168.1.5/32"`). Matches when `request.ip` is present and falls in at least one CIDR.
   - `deniedIpCidrs?: string[]`: IPv4 CIDR blocklist. Fails the condition if `request.ip` falls in any listed CIDR.
   - `timeWindowUtc?: { startHour: number; endHour: number }`: 0..23 UTC hour window checked against `request.hourUtc`. Supports standard (`start <= end`, inclusive of `start`, exclusive of `end`) and overnight wrap (`start > end`, e.g., `22` to `6` matches `hour >= 22 || hour < 6`).
3. **Audit trace (`result.trace`)**:
   - `EvaluationResult` now includes `trace: RuleTraceEntry[]` where each entry has `{ ruleId: string; matched: boolean; reason: string }`, recording every evaluated rule in order and why it matched or did not match.

Do not modify `/app/tests/v1.test.ts` or `/app/tests/v2.test.ts`. Verify with `tsc --noEmit && node --test tests/v1.test.ts tests/v2.test.ts`.
