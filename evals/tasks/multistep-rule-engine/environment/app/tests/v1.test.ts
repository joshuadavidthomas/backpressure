import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { evaluate, matchResource, type PolicyRule } from "../src/engine.ts";

describe("v1 resource glob matching", () => {
  it("matches exact paths, single-segment *, and multi-segment **", () => {
    assert.equal(matchResource("docs/public/readme", "docs/public/readme"), true);
    assert.equal(matchResource("docs/public/readme", "docs/public/other"), false);
    assert.equal(matchResource("docs/*/readme", "docs/team/readme"), true);
    assert.equal(matchResource("docs/*/readme", "docs/a/b/readme"), false);
    assert.equal(matchResource("docs/**", "docs/a/b/c"), true);
    assert.equal(matchResource("docs/**", "docs"), true);
    assert.equal(matchResource("docs/**/secret", "docs/a/b/secret"), true);
    assert.equal(matchResource("docs/**/secret", "docs/secret"), true);
    assert.equal(matchResource("**", "anything/at/all"), true);
  });
});

describe("v1 RBAC evaluation", () => {
  const rules: PolicyRule[] = [
    {
      id: "allow-readers",
      effect: "allow",
      roles: ["reader", "editor"],
      actions: ["read"],
      resources: ["docs/**"],
    },
    {
      id: "allow-editors-write",
      effect: "allow",
      roles: ["editor"],
      actions: ["write", "delete"],
      resources: ["docs/team/*"],
    },
    {
      id: "deny-archived",
      effect: "deny",
      roles: ["*"],
      actions: ["write", "delete"],
      resources: ["docs/team/archive"],
    },
  ];

  it("denies by default when no rule matches", () => {
    const res = evaluate(rules, {
      principal: "u1",
      roles: ["guest"],
      action: "read",
      resource: "docs/team/spec",
    });
    assert.equal(res.allowed, false);
    assert.equal(res.matchedRuleId, null);
  });

  it("allows matching role, action, and resource", () => {
    const res = evaluate(rules, {
      principal: "u2",
      roles: ["reader"],
      action: "read",
      resource: "docs/team/spec",
    });
    assert.equal(res.allowed, true);
    assert.equal(res.matchedRuleId, "allow-readers");
  });

  it("enforces deny over allow when both match", () => {
    const res = evaluate(rules, {
      principal: "u3",
      roles: ["editor"],
      action: "delete",
      resource: "docs/team/archive",
    });
    assert.equal(res.allowed, false);
    assert.equal(res.matchedRuleId, "deny-archived");
  });

  it("supports wildcard actions and roles", () => {
    const adminRule: PolicyRule[] = [
      {
        id: "admin-all",
        effect: "allow",
        roles: ["admin"],
        actions: ["*"],
        resources: ["**"],
      },
    ];
    const res = evaluate(adminRule, {
      principal: "root",
      roles: ["admin"],
      action: "purge",
      resource: "billing/2026/q4",
    });
    assert.equal(res.allowed, true);
    assert.equal(res.matchedRuleId, "admin-all");
  });
});
