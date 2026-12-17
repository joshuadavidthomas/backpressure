#!/usr/bin/env bash
set -euo pipefail

cat > /app/src/conditions.ts <<'TS'
export interface TimeWindowUtc {
  startHour: number;
  endHour: number;
}

export interface RuleConditions {
  ipCidrs?: string[];
  deniedIpCidrs?: string[];
  timeWindowUtc?: TimeWindowUtc;
}

function parseIpv4(ip: string): number | null {
  const parts = ip.trim().split(".");
  if (parts.length !== 4) {
    return null;
  }
  let acc = 0;
  for (const part of parts) {
    if (!/^\d+$/.test(part)) {
      return null;
    }
    const octet = Number(part);
    if (octet < 0 || octet > 255) {
      return null;
    }
    acc = ((acc << 8) | octet) >>> 0;
  }
  return acc;
}

export function ipInCidr(ip: string, cidr: string): boolean {
  const [netRaw, prefixRaw] = cidr.split("/");
  if (!netRaw || prefixRaw === undefined) {
    return false;
  }
  const ipNum = parseIpv4(ip);
  const netNum = parseIpv4(netRaw);
  const prefix = Number(prefixRaw);
  if (ipNum === null || netNum === null || !Number.isInteger(prefix) || prefix < 0 || prefix > 32) {
    return false;
  }
  if (prefix === 0) {
    return true;
  }
  const mask = (0xffffffff << (32 - prefix)) >>> 0;
  return (ipNum & mask) === (netNum & mask);
}

export function hourInWindow(hourUtc: number, window: TimeWindowUtc): boolean {
  if (window.startHour === window.endHour) {
    return true;
  }
  if (window.startHour < window.endHour) {
    return hourUtc >= window.startHour && hourUtc < window.endHour;
  }
  return hourUtc >= window.startHour || hourUtc < window.endHour;
}

export function collectTenantLineage(
  tenant: string | undefined,
  hierarchy: Readonly<Record<string, string>> | undefined,
): Set<string> {
  const lineage = new Set<string>();
  let current = tenant;
  while (current !== undefined && !lineage.has(current)) {
    lineage.add(current);
    current = hierarchy?.[current];
  }
  return lineage;
}

export function checkConditions(
  conditions: RuleConditions | undefined,
  ip: string | undefined,
  hourUtc: number | undefined,
): string | null {
  if (!conditions) {
    return null;
  }
  if (conditions.ipCidrs && conditions.ipCidrs.length > 0) {
    if (!ip || !conditions.ipCidrs.some((cidr) => ipInCidr(ip, cidr))) {
      return "ip not in allowed CIDRs";
    }
  }
  if (conditions.deniedIpCidrs && ip) {
    if (conditions.deniedIpCidrs.some((cidr) => ipInCidr(ip, cidr))) {
      return "ip in denied CIDR";
    }
  }
  if (conditions.timeWindowUtc) {
    if (hourUtc === undefined || !hourInWindow(hourUtc, conditions.timeWindowUtc)) {
      return "outside allowed UTC window";
    }
  }
  return null;
}
TS

cat > /app/src/engine.ts <<'TS'
import {
  checkConditions,
  collectTenantLineage,
  type RuleConditions,
  type TimeWindowUtc,
} from "./conditions.ts";

export type { RuleConditions, TimeWindowUtc };
export type Effect = "allow" | "deny";

export interface PolicyRule {
  id: string;
  effect: Effect;
  roles: string[];
  actions: string[];
  resources: string[];
  tenant?: string;
  conditions?: RuleConditions;
}

export interface AccessRequest {
  principal: string;
  roles: string[];
  action: string;
  resource: string;
  tenant?: string;
  tenantHierarchy?: Record<string, string>;
  ip?: string;
  hourUtc?: number;
}

export interface RuleTraceEntry {
  ruleId: string;
  matched: boolean;
  reason: string;
}

export interface EvaluationResult {
  allowed: boolean;
  matchedRuleId: string | null;
  reason: string;
  trace: RuleTraceEntry[];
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

function diagnoseRule(
  rule: PolicyRule,
  request: AccessRequest,
  tenants: ReadonlySet<string>,
): RuleTraceEntry {
  if (rule.tenant && rule.tenant !== "*" && !tenants.has(rule.tenant)) {
    return { ruleId: rule.id, matched: false, reason: "tenant mismatch" };
  }
  const roleOk = rule.roles.includes("*") || rule.roles.some((r) => request.roles.includes(r));
  if (!roleOk) {
    return { ruleId: rule.id, matched: false, reason: "role mismatch" };
  }
  const actionOk = rule.actions.includes("*") || rule.actions.includes(request.action);
  if (!actionOk) {
    return { ruleId: rule.id, matched: false, reason: "action mismatch" };
  }
  if (!rule.resources.some((pattern) => matchResource(pattern, request.resource))) {
    return { ruleId: rule.id, matched: false, reason: "resource mismatch" };
  }
  const condFailure = checkConditions(rule.conditions, request.ip, request.hourUtc);
  if (condFailure !== null) {
    return { ruleId: rule.id, matched: false, reason: condFailure };
  }
  return { ruleId: rule.id, matched: true, reason: `matched (${rule.effect})` };
}

export function evaluate(rules: readonly PolicyRule[], request: AccessRequest): EvaluationResult {
  const tenants = collectTenantLineage(request.tenant, request.tenantHierarchy);
  const trace: RuleTraceEntry[] = [];
  let winningDeny: PolicyRule | null = null;
  let winningAllow: PolicyRule | null = null;

  for (const rule of rules) {
    const entry = diagnoseRule(rule, request, tenants);
    trace.push(entry);
    if (!entry.matched) {
      continue;
    }
    if (rule.effect === "deny" && winningDeny === null) {
      winningDeny = rule;
    } else if (rule.effect === "allow" && winningAllow === null) {
      winningAllow = rule;
    }
  }

  if (winningDeny !== null) {
    return {
      allowed: false,
      matchedRuleId: winningDeny.id,
      reason: `denied by ${winningDeny.id}`,
      trace,
    };
  }
  if (winningAllow !== null) {
    return {
      allowed: true,
      matchedRuleId: winningAllow.id,
      reason: `allowed by ${winningAllow.id}`,
      trace,
    };
  }
  return { allowed: false, matchedRuleId: null, reason: "no matching rule", trace };
}
TS
