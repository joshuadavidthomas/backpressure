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

export function matchResource(pattern: string, resource: string): boolean {
  throw new Error("not implemented");
}

export function evaluate(_rules: readonly PolicyRule[], _request: AccessRequest): EvaluationResult {
  throw new Error("not implemented");
}
