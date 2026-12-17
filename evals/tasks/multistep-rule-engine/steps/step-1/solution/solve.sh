#!/usr/bin/env bash
set -euo pipefail

cat > /app/src/engine.ts <<'TS'
export type Effect = "allow" | "deny";

export interface PolicyRule {
  id: string;
  effect: Effect;
  roles: string[];
  actions: string[];
  resources: string[];
}

export interface AccessRequest {
  principal: string;
  roles: string[];
  action: string;
  resource: string;
}

export interface EvaluationResult {
  allowed: boolean;
  matchedRuleId: string | null;
  reason: string;
}

function splitSegments(path: string): string[] {
  return path.split("/").filter((seg) => seg.length > 0);
}

function matchSegments(
  pat: readonly string[],
  res: readonly string[],
  pi: number,
  ri: number,
): boolean {
  if (pi === pat.length) {
    return ri === res.length;
  }
  if (pat[pi] === "**") {
    for (let nextRi = ri; nextRi <= res.length; nextRi += 1) {
      if (matchSegments(pat, res, pi + 1, nextRi)) {
        return true;
      }
    }
    return false;
  }
  if (ri === res.length) {
    return false;
  }
  if (pat[pi] !== "*" && pat[pi] !== res[ri]) {
    return false;
  }
  return matchSegments(pat, res, pi + 1, ri + 1);
}

export function matchResource(pattern: string, resource: string): boolean {
  return matchSegments(splitSegments(pattern), splitSegments(resource), 0, 0);
}

function ruleMatches(rule: PolicyRule, request: AccessRequest): boolean {
  const roleOk = rule.roles.includes("*") || rule.roles.some((r) => request.roles.includes(r));
  if (!roleOk) {
    return false;
  }
  const actionOk = rule.actions.includes("*") || rule.actions.includes(request.action);
  if (!actionOk) {
    return false;
  }
  return rule.resources.some((pattern) => matchResource(pattern, request.resource));
}

export function evaluate(rules: readonly PolicyRule[], request: AccessRequest): EvaluationResult {
  let firstAllow: PolicyRule | null = null;
  for (const rule of rules) {
    if (!ruleMatches(rule, request)) {
      continue;
    }
    if (rule.effect === "deny") {
      return { allowed: false, matchedRuleId: rule.id, reason: `denied by ${rule.id}` };
    }
    if (firstAllow === null) {
      firstAllow = rule;
    }
  }
  if (firstAllow !== null) {
    return { allowed: true, matchedRuleId: firstAllow.id, reason: `allowed by ${firstAllow.id}` };
  }
  return { allowed: false, matchedRuleId: null, reason: "no matching rule" };
}
TS
