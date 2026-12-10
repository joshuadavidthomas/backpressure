import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  QuotaTracker,
  detectConflicts,
  evaluate,
  evaluateWithQuota,
  type PolicyRule,
} from "../src/engine.ts";

describe("v3 priority tiers", () => {
  const rules: PolicyRule[] = [
    {
      id: "deny-prod-default",
      effect: "deny",
      priority: 0,
      roles: ["*"],
      actions: ["delete"],
      resources: ["prod/**"],
    },
    {
      id: "breakglass-allow",
      effect: "allow",
      priority: 10,
      roles: ["oncall"],
      actions: ["delete"],
      resources: ["prod/cache/*"],
    },
    {
      id: "hard-lock",
      effect: "deny",
      priority: 10,
      roles: ["oncall"],
      actions: ["delete"],
      resources: ["prod/cache/primary"],
    },
  ];

  it("higher priority allow overrides lower priority deny", () => {
    const res = evaluate(rules, {
      principal: "sre-1",
      roles: ["oncall"],
      action: "delete",
      resource: "prod/cache/edge",
    });
    assert.equal(res.allowed, true);
    assert.equal(res.matchedRuleId, "breakglass-allow");
  });

  it("equal highest priority still prefers deny over allow", () => {
    const res = evaluate(rules, {
      principal: "sre-1",
      roles: ["oncall"],
      action: "delete",
      resource: "prod/cache/primary",
    });
    assert.equal(res.allowed, false);
    assert.equal(res.matchedRuleId, "hard-lock");
  });
});

describe("v3 rate-limit quotas", () => {
  const rules: PolicyRule[] = [
    {
      id: "limited-export",
      effect: "allow",
      roles: ["analyst"],
      actions: ["export"],
      resources: ["reports/**"],
      rateLimit: { maxRequests: 2, windowSeconds: 60 },
    },
  ];

  it("enforces sliding window quota per (rule, principal)", () => {
    const tracker = new QuotaTracker();
    const alice = {
      principal: "alice",
      roles: ["analyst"],
      action: "export",
      resource: "reports/q4",
    };
    const bob = { ...alice, principal: "bob" };

    assert.equal(evaluateWithQuota(rules, alice, tracker, 100).allowed, true);
    assert.equal(evaluateWithQuota(rules, alice, tracker, 120).allowed, true);

    const third = evaluateWithQuota(rules, alice, tracker, 150);
    assert.equal(third.allowed, false);
    assert.equal(third.rateLimited, true);
    assert.equal(third.matchedRuleId, "limited-export");

    // Different principal has independent quota
    assert.equal(evaluateWithQuota(rules, bob, tracker, 150).allowed, true);

    // At t=160, the t=100 request fell out of the 60s sliding window
    const afterWindow = evaluateWithQuota(rules, alice, tracker, 160);
    assert.equal(afterWindow.allowed, true);
    assert.equal(afterWindow.rateLimited, false);
  });
});

describe("v3 static conflict detection", () => {
  it("detects contradictions at the same priority", () => {
    const rules: PolicyRule[] = [
      {
        id: "r-allow",
        effect: "allow",
        priority: 5,
        roles: ["editor"],
        actions: ["write"],
        resources: ["docs/**"],
      },
      {
        id: "r-deny",
        effect: "deny",
        priority: 5,
        roles: ["editor"],
        actions: ["write"],
        resources: ["docs/legal/*"],
      },
    ];
    const conflicts = detectConflicts(rules);
    assert.deepEqual(conflicts, [
      { ruleA: "r-allow", ruleB: "r-deny", kind: "contradiction" },
    ]);
  });

  it("detects shadowed lower-priority rules", () => {
    const rules: PolicyRule[] = [
      {
        id: "broad-deny",
        effect: "deny",
        priority: 20,
        roles: ["*"],
        actions: ["*"],
        resources: ["**"],
      },
      {
        id: "narrow-allow",
        effect: "allow",
        priority: 5,
        roles: ["reader"],
        actions: ["read"],
        resources: ["docs/public"],
      },
    ];
    const conflicts = detectConflicts(rules);
    assert.deepEqual(conflicts, [
      { ruleA: "broad-deny", ruleB: "narrow-allow", kind: "shadowed" },
    ]);
  });

  it("ignores disjoint time windows and disjoint roles", () => {
    const rules: PolicyRule[] = [
      {
        id: "day-allow",
        effect: "allow",
        roles: ["ops"],
        actions: ["restart"],
        resources: ["prod/**"],
        conditions: { timeWindowUtc: { startHour: 9, endHour: 17 } },
      },
      {
        id: "night-deny",
        effect: "deny",
        roles: ["ops"],
        actions: ["restart"],
        resources: ["prod/**"],
        conditions: { timeWindowUtc: { startHour: 20, endHour: 4 } },
      },
      {
        id: "finance-only",
        effect: "deny",
        roles: ["finance"],
        actions: ["restart"],
        resources: ["prod/**"],
      },
    ];
    assert.deepEqual(detectConflicts(rules), []);
  });
});
