#!/usr/bin/env bash
set -euo pipefail

cat > /app/src/conflicts.ts <<'TS'
import { hourInWindow, type TimeWindowUtc } from "./conditions.ts";
import type { PolicyRule } from "./engine.ts";
import { matchResource } from "./engine.ts";

export interface RuleConflict {
  ruleA: string;
  ruleB: string;
  kind: "contradiction" | "shadowed";
}

function tenantsOverlap(a: string | undefined, b: string | undefined): boolean {
  if (!a || a === "*" || !b || b === "*") {
    return true;
  }
  return a === b;
}

function listOverlaps(a: readonly string[], b: readonly string[], wildcard: string): boolean {
  if (a.includes(wildcard) || b.includes(wildcard)) {
    return true;
  }
  return a.some((item) => b.includes(item));
}

function resourcesOverlap(a: readonly string[], b: readonly string[]): boolean {
  for (const pa of a) {
    for (const pb of b) {
      if (pa === "**" || pb === "**" || pa === pb || matchResource(pa, pb) || matchResource(pb, pa)) {
        return true;
      }
    }
  }
  return false;
}

function windowsOverlap(a: TimeWindowUtc | undefined, b: TimeWindowUtc | undefined): boolean {
  if (!a || !b) {
    return true;
  }
  for (let hour = 0; hour < 24; hour += 1) {
    if (hourInWindow(hour, a) && hourInWindow(hour, b)) {
      return true;
    }
  }
  return false;
}

function coversList(broad: readonly string[], narrow: readonly string[], wildcard: string): boolean {
  if (broad.includes(wildcard)) {
    return true;
  }
  return narrow.every((item) => broad.includes(item));
}

function coversResources(broad: readonly string[], narrow: readonly string[]): boolean {
  if (broad.includes("**")) {
    return true;
  }
  return narrow.every((nb) => broad.some((ba) => ba === nb || matchResource(ba, nb)));
}

function ruleShadows(broad: PolicyRule, narrow: PolicyRule): boolean {
  if (broad.conditions) {
    return false;
  }
  const tenantCovers = !broad.tenant || broad.tenant === "*" || broad.tenant === narrow.tenant;
  return (
    tenantCovers &&
    coversList(broad.roles, narrow.roles, "*") &&
    coversList(broad.actions, narrow.actions, "*") &&
    coversResources(broad.resources, narrow.resources)
  );
}

function classifyPair(ruleA: PolicyRule, ruleB: PolicyRule): RuleConflict | null {
  if (
    !tenantsOverlap(ruleA.tenant, ruleB.tenant) ||
    !listOverlaps(ruleA.roles, ruleB.roles, "*") ||
    !listOverlaps(ruleA.actions, ruleB.actions, "*") ||
    !resourcesOverlap(ruleA.resources, ruleB.resources)
  ) {
    return null;
  }
  if (!windowsOverlap(ruleA.conditions?.timeWindowUtc, ruleB.conditions?.timeWindowUtc)) {
    return null;
  }

  const priA = ruleA.priority ?? 0;
  const priB = ruleB.priority ?? 0;
  if (priA > priB && ruleShadows(ruleA, ruleB)) {
    return { ruleA: ruleA.id, ruleB: ruleB.id, kind: "shadowed" };
  }
  if (priA === priB && ruleA.effect !== ruleB.effect) {
    return { ruleA: ruleA.id, ruleB: ruleB.id, kind: "contradiction" };
  }
  if (priA === priB && ruleA.effect === ruleB.effect && ruleShadows(ruleA, ruleB)) {
    return { ruleA: ruleA.id, ruleB: ruleB.id, kind: "shadowed" };
  }
  return null;
}

export function detectConflicts(rules: readonly PolicyRule[]): RuleConflict[] {
  const conflicts: RuleConflict[] = [];
  for (let i = 0; i < rules.length; i += 1) {
    for (let j = i + 1; j < rules.length; j += 1) {
      const conflict = classifyPair(rules[i], rules[j]);
      if (conflict !== null) {
        conflicts.push(conflict);
      }
    }
  }
  return conflicts;
}
TS

cat > /app/src/quota.ts <<'TS'
export interface RateLimitConfig {
  maxRequests: number;
  windowSeconds: number;
}

export class QuotaTracker {
  private readonly buckets = new Map<string, number[]>();

  tryConsume(ruleId: string, principal: string, limit: RateLimitConfig, nowSeconds: number): boolean {
    const key = `${ruleId}\0${principal}`;
    const cutoff = nowSeconds - limit.windowSeconds;
    const recent = (this.buckets.get(key) ?? []).filter((ts) => ts > cutoff);
    if (recent.length >= limit.maxRequests) {
      this.buckets.set(key, recent);
      return false;
    }
    recent.push(nowSeconds);
    this.buckets.set(key, recent);
    return true;
  }
}
TS

cat > /app/src/engine.ts <<'TS'
import {
  checkConditions,
  collectTenantLineage,
  type RuleConditions,
  type TimeWindowUtc,
} from "./conditions.ts";
import { detectConflicts, type RuleConflict } from "./conflicts.ts";
import { QuotaTracker, type RateLimitConfig } from "./quota.ts";

export { QuotaTracker, detectConflicts };
export type { RateLimitConfig, RuleConditions, RuleConflict, TimeWindowUtc };
export type Effect = "allow" | "deny";

export interface PolicyRule {
  id: string;
  effect: Effect;
  roles: string[];
  actions: string[];
  resources: string[];
  tenant?: string;
  priority?: number;
  conditions?: RuleConditions;
  rateLimit?: RateLimitConfig;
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
  rateLimited?: boolean;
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

function pickWinner(matched: readonly PolicyRule[]): PolicyRule | null {
  if (matched.length === 0) {
    return null;
  }
  let topPriority = matched[0].priority ?? 0;
  for (const rule of matched) {
    const pri = rule.priority ?? 0;
    if (pri > topPriority) {
      topPriority = pri;
    }
  }
  const topRules = matched.filter((rule) => (rule.priority ?? 0) === topPriority);
  return topRules.find((rule) => rule.effect === "deny") ?? topRules[0];
}

export function evaluate(rules: readonly PolicyRule[], request: AccessRequest): EvaluationResult {
  const tenants = collectTenantLineage(request.tenant, request.tenantHierarchy);
  const trace: RuleTraceEntry[] = [];
  const matched: PolicyRule[] = [];

  for (const rule of rules) {
    const entry = diagnoseRule(rule, request, tenants);
    trace.push(entry);
    if (entry.matched) {
      matched.push(rule);
    }
  }

  const winner = pickWinner(matched);
  if (winner === null) {
    return { allowed: false, matchedRuleId: null, reason: "no matching rule", trace };
  }
  const allowed = winner.effect === "allow";
  return {
    allowed,
    matchedRuleId: winner.id,
    reason: `${allowed ? "allowed" : "denied"} by ${winner.id}`,
    trace,
  };
}

export function evaluateWithQuota(
  rules: readonly PolicyRule[],
  request: AccessRequest,
  tracker: QuotaTracker,
  nowSeconds: number,
): EvaluationResult {
  const result = evaluate(rules, request);
  if (!result.allowed || result.matchedRuleId === null) {
    return { ...result, rateLimited: false };
  }
  const winner = rules.find((r) => r.id === result.matchedRuleId);
  if (!winner?.rateLimit) {
    return { ...result, rateLimited: false };
  }
  const withinQuota = tracker.tryConsume(
    winner.id,
    request.principal,
    winner.rateLimit,
    nowSeconds,
  );
  if (!withinQuota) {
    return {
      allowed: false,
      matchedRuleId: winner.id,
      reason: `rate limit exceeded for ${winner.id}`,
      trace: result.trace,
      rateLimited: true,
    };
  }
  return { ...result, rateLimited: false };
}
TS
