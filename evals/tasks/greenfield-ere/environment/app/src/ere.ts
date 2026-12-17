export interface MatchResult {
  text: string;
  start: number;
  end: number;
}

export interface CompiledRegex {
  readonly pattern: string;
  test(input: string): boolean;
  match(input: string): MatchResult | null;
  findAll(input: string): MatchResult[];
}

export function compile(_pattern: string): CompiledRegex {
  throw new Error("not implemented");
}

export function test(pattern: string, input: string): boolean {
  return compile(pattern).test(input);
}

export function match(pattern: string, input: string): MatchResult | null {
  return compile(pattern).match(input);
}

export function findAll(pattern: string, input: string): MatchResult[] {
  return compile(pattern).findAll(input);
}
