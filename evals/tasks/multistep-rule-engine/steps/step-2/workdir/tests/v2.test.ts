import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { evaluate, type PolicyRule } from "../src/engine.ts";

describe("v2 tenant hierarchy", () => {
  const hierarchy = {
    "sub-team": "eng",
    eng: "acme",
    "cycle-a": "cycle-b",
    "cycle-b": "cycle-a",
  };

  const rules: PolicyRule[] = [
    {
      id: "acme-read",
      effect: "allow",
      tenant: "acme",
      roles: ["member"],
      actions: ["read"],
      resources: ["repos/**"],
    },
    {
      id: "other-org",
      effect: "allow",
      tenant: "globex",
      roles: ["member"],
      actions: ["read"],
      resources: ["repos/**"],
    },
  ];

  it("inherits rules from ancestor tenants", () => {
    const res = evaluate(rules, {
      principal: "alice",
      roles: ["member"],
      action: "read",
      resource: "repos/core/api",
      tenant: "sub-team",
      tenantHierarchy: hierarchy,
    });
    assert.equal(res.allowed, true);
    assert.equal(res.matchedRuleId, "acme-read");
  });

  it("blocks access across unrelated tenants and survives hierarchy cycles", () => {
    const res = evaluate(rules, {
      principal: "bob",
      roles: ["member"],
      action: "read",
      resource: "repos/core/api",
      tenant: "cycle-a",
      tenantHierarchy: hierarchy,
    });
    assert.equal(res.allowed, false);
  });
});

describe("v2 IPv4 CIDR and time-window conditions", () => {
  const rules: PolicyRule[] = [
    {
      id: "office-daytime",
      effect: "allow",
      roles: ["eng"],
      actions: ["deploy"],
      resources: ["prod/**"],
      conditions: {
        ipCidrs: ["10.20.0.0/16", "192.168.5.42/32"],
        deniedIpCidrs: ["10.20.99.0/24"],
        timeWindowUtc: { startHour: 9, endHour: 17 },
      },
    },
    {
      id: "overnight-maintenance",
      effect: "allow",
      roles: ["ops"],
      actions: ["restart"],
      resources: ["prod/**"],
      conditions: {
        timeWindowUtc: { startHour: 22, endHour: 6 },
      },
    },
  ];

  it("allows inside CIDR and daytime window", () => {
    const res = evaluate(rules, {
      principal: "dev1",
      roles: ["eng"],
      action: "deploy",
      resource: "prod/api",
      ip: "10.20.1.8",
      hourUtc: 14,
    });
    assert.equal(res.allowed, true);
    assert.equal(res.matchedRuleId, "office-daytime");
  });

  it("rejects denied sub-CIDR and out-of-window hours", () => {
    const blockedIp = evaluate(rules, {
      principal: "dev1",
      roles: ["eng"],
      action: "deploy",
      resource: "prod/api",
      ip: "10.20.99.4",
      hourUtc: 14,
    });
    assert.equal(blockedIp.allowed, false);

    const lateHour = evaluate(rules, {
      principal: "dev1",
      roles: ["eng"],
      action: "deploy",
      resource: "prod/api",
      ip: "192.168.5.42",
      hourUtc: 17,
    });
    assert.equal(lateHour.allowed, false);
  });

  it("supports overnight wrap time windows", () => {
    assert.equal(
      evaluate(rules, {
        principal: "ops1",
        roles: ["ops"],
        action: "restart",
        resource: "prod/db",
        hourUtc: 23,
      }).allowed,
      true,
    );
    assert.equal(
      evaluate(rules, {
        principal: "ops1",
        roles: ["ops"],
        action: "restart",
        resource: "prod/db",
        hourUtc: 3,
      }).allowed,
      true,
    );
    assert.equal(
      evaluate(rules, {
        principal: "ops1",
        roles: ["ops"],
        action: "restart",
        resource: "prod/db",
        hourUtc: 12,
      }).allowed,
      false,
    );
  });

  it("emits a trace entry per evaluated rule", () => {
    const res = evaluate(rules, {
      principal: "dev1",
      roles: ["eng"],
      action: "deploy",
      resource: "prod/api",
      ip: "203.0.113.10",
      hourUtc: 14,
    });
    assert.equal(res.allowed, false);
    assert.ok(Array.isArray(res.trace));
    assert.equal(res.trace.length, 2);
    assert.equal(res.trace[0].ruleId, "office-daytime");
    assert.equal(res.trace[0].matched, false);
    assert.equal(res.trace[1].ruleId, "overnight-maintenance");
    assert.equal(res.trace[1].matched, false);
  });
});
