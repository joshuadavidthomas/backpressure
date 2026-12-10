#!/usr/bin/env bash
set -euo pipefail

cat > /app/src/ere.ts <<'TS'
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

type CharMatcher = (ch: string) => boolean;

type AstNode =
  | { kind: "empty" }
  | { kind: "char"; test: CharMatcher }
  | { kind: "anchor"; anchor: "start" | "end" }
  | { kind: "concat"; items: AstNode[] }
  | { kind: "alt"; branches: AstNode[] }
  | { kind: "repeat"; node: AstNode; min: number; max: number | null };

type State =
  | { kind: "match" }
  | { kind: "split"; out1: number; out2: number }
  | { kind: "anchor"; anchor: "start" | "end"; out: number }
  | { kind: "char"; test: CharMatcher; out: number };

const POSIX_CLASSES: Readonly<Record<string, CharMatcher>> = {
  digit: (ch) => ch >= "0" && ch <= "9",
  lower: (ch) => ch >= "a" && ch <= "z",
  upper: (ch) => ch >= "A" && ch <= "Z",
  alpha: (ch) => (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z"),
  alnum: (ch) =>
    (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || (ch >= "0" && ch <= "9"),
  space: (ch) =>
    ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "\f" || ch === "\v",
};

class Parser {
  private readonly src: string;
  private pos = 0;

  constructor(src: string) {
    this.src = src;
  }

  parse(): AstNode {
    const ast = this.parseAlternation();
    if (this.pos < this.src.length) {
      throw new Error(`Unexpected character '${this.src[this.pos]}' at ${this.pos}`);
    }
    return ast;
  }

  private peek(): string | undefined {
    return this.src[this.pos];
  }

  private parseAlternation(): AstNode {
    const branches: AstNode[] = [this.parseConcat()];
    while (this.peek() === "|") {
      this.pos += 1;
      branches.push(this.parseConcat());
    }
    return branches.length === 1 ? branches[0] : { kind: "alt", branches };
  }

  private parseConcat(): AstNode {
    const items: AstNode[] = [];
    while (this.pos < this.src.length) {
      const ch = this.peek();
      if (ch === "|" || ch === ")") {
        break;
      }
      items.push(this.parseQuantified());
    }
    if (items.length === 0) {
      return { kind: "empty" };
    }
    return items.length === 1 ? items[0] : { kind: "concat", items };
  }

  private parseQuantified(): AstNode {
    let node = this.parseAtom();
    while (this.pos < this.src.length) {
      const ch = this.peek();
      if (ch === "*") {
        this.pos += 1;
        node = { kind: "repeat", node, min: 0, max: null };
      } else if (ch === "+") {
        this.pos += 1;
        node = { kind: "repeat", node, min: 1, max: null };
      } else if (ch === "?") {
        this.pos += 1;
        node = { kind: "repeat", node, min: 0, max: 1 };
      } else if (ch === "{") {
        const bounds = this.parseBounds();
        node = { kind: "repeat", node, min: bounds.min, max: bounds.max };
      } else {
        break;
      }
    }
    return node;
  }

  private parseBounds(): { min: number; max: number | null } {
    this.pos += 1; // consume '{'
    const min = this.parseUint();
    if (min === null) {
      throw new Error(`Invalid repetition lower bound at ${this.pos}`);
    }
    if (this.peek() === "}") {
      this.pos += 1;
      return { min, max: min };
    }
    if (this.peek() !== ",") {
      throw new Error(`Expected ',' or '}' in repetition at ${this.pos}`);
    }
    this.pos += 1;
    if (this.peek() === "}") {
      this.pos += 1;
      return { min, max: null };
    }
    const max = this.parseUint();
    if (max === null || this.peek() !== "}") {
      throw new Error(`Invalid repetition upper bound at ${this.pos}`);
    }
    this.pos += 1;
    if (max < min) {
      throw new Error(`Repetition upper bound ${max} < lower bound ${min}`);
    }
    return { min, max };
  }

  private parseUint(): number | null {
    const start = this.pos;
    while (this.pos < this.src.length) {
      const ch = this.src[this.pos];
      if (ch < "0" || ch > "9") {
        break;
      }
      this.pos += 1;
    }
    if (this.pos === start) {
      return null;
    }
    return Number(this.src.slice(start, this.pos));
  }

  private parseAtom(): AstNode {
    const ch = this.peek();
    if (ch === undefined) {
      throw new Error("Unexpected end of pattern");
    }
    if (ch === "*" || ch === "+" || ch === "?" || ch === "{") {
      throw new Error(`Quantifier '${ch}' has no preceding atom at ${this.pos}`);
    }
    if (ch === "^") {
      this.pos += 1;
      return { kind: "anchor", anchor: "start" };
    }
    if (ch === "$") {
      this.pos += 1;
      return { kind: "anchor", anchor: "end" };
    }
    if (ch === ".") {
      this.pos += 1;
      return { kind: "char", test: (c) => c !== "\n" };
    }
    if (ch === "\\") {
      this.pos += 1;
      const escaped = this.peek();
      if (escaped === undefined) {
        throw new Error("Trailing backslash in pattern");
      }
      this.pos += 1;
      return { kind: "char", test: (c) => c === escaped };
    }
    if (ch === "(") {
      this.pos += 1;
      const inner = this.parseAlternation();
      if (this.peek() !== ")") {
        throw new Error("Unclosed group '('");
      }
      this.pos += 1;
      return inner;
    }
    if (ch === "[") {
      return { kind: "char", test: this.parseBracket() };
    }
    this.pos += 1;
    return { kind: "char", test: (c) => c === ch };
  }

  private parseBracket(): CharMatcher {
    this.pos += 1; // consume '['
    let negated = false;
    if (this.peek() === "^") {
      negated = true;
      this.pos += 1;
    }
    const matchers: CharMatcher[] = [];
    let first = true;
    while (this.pos < this.src.length) {
      if (this.peek() === "]" && !first) {
        this.pos += 1;
        return (ch) => {
          const hit = matchers.some((fn) => fn(ch));
          return negated ? !hit : hit;
        };
      }
      first = false;
      matchers.push(this.parseBracketItem());
    }
    throw new Error("Unclosed bracket expression '['");
  }

  private parseBracketItem(): CharMatcher {
    if (this.src.startsWith("[:", this.pos)) {
      const close = this.src.indexOf(":]", this.pos + 2);
      if (close === -1) {
        throw new Error("Unclosed POSIX character class");
      }
      const name = this.src.slice(this.pos + 2, close);
      const matcher = POSIX_CLASSES[name];
      if (!matcher) {
        throw new Error(`Unknown POSIX character class '[:${name}:]'`);
      }
      this.pos = close + 2;
      return matcher;
    }

    const startChar = this.src[this.pos];
    this.pos += 1;
    if (this.peek() === "-" && this.pos + 1 < this.src.length && this.src[this.pos + 1] !== "]") {
      this.pos += 1;
      const endChar = this.src[this.pos];
      this.pos += 1;
      if (startChar > endChar) {
        throw new Error(`Invalid character range '${startChar}-${endChar}'`);
      }
      return (ch) => ch >= startChar && ch <= endChar;
    }
    return (ch) => ch === startChar;
  }
}

class NfaBuilder {
  readonly states: State[] = [];

  build(node: AstNode): { start: number; states: State[] } {
    const matchState = this.add({ kind: "match" });
    const start = this.compileNode(node, matchState);
    return { start, states: this.states };
  }

  private add(state: State): number {
    this.states.push(state);
    return this.states.length - 1;
  }

  private compileNode(node: AstNode, next: number): number {
    switch (node.kind) {
      case "empty":
        return next;
      case "char":
        return this.add({ kind: "char", test: node.test, out: next });
      case "anchor":
        return this.add({ kind: "anchor", anchor: node.anchor, out: next });
      case "concat":
        return this.compileConcat(node.items, next);
      case "alt":
        return this.compileAlt(node.branches, next);
      case "repeat":
        return this.compileRepeat(node.node, node.min, node.max, next);
    }
  }

  private compileConcat(items: AstNode[], next: number): number {
    let target = next;
    for (let i = items.length - 1; i >= 0; i -= 1) {
      target = this.compileNode(items[i], target);
    }
    return target;
  }

  private compileAlt(branches: AstNode[], next: number): number {
    let entry = this.compileNode(branches[branches.length - 1], next);
    for (let i = branches.length - 2; i >= 0; i -= 1) {
      const left = this.compileNode(branches[i], next);
      entry = this.add({ kind: "split", out1: left, out2: entry });
    }
    return entry;
  }

  private compileRepeat(body: AstNode, min: number, max: number | null, next: number): number {
    let tail = next;
    if (max === null) {
      const splitId = this.add({ kind: "split", out1: next, out2: next });
      const bodyStart = this.compileNode(body, splitId);
      this.states[splitId] = { kind: "split", out1: bodyStart, out2: next };
      tail = splitId;
    } else {
      for (let i = min; i < max; i += 1) {
        const bodyStart = this.compileNode(body, tail);
        tail = this.add({ kind: "split", out1: bodyStart, out2: tail });
      }
    }
    for (let i = 0; i < min; i += 1) {
      tail = this.compileNode(body, tail);
    }
    return tail;
  }
}

function epsilonClosure(
  states: readonly State[],
  seeds: Iterable<number>,
  pos: number,
  inputLen: number,
): Set<number> {
  const visited = new Set<number>();
  const stack = [...seeds];
  while (stack.length > 0) {
    const id = stack.pop()!;
    if (visited.has(id)) {
      continue;
    }
    visited.add(id);
    const st = states[id];
    if (st.kind === "split") {
      stack.push(st.out1, st.out2);
    } else if (st.kind === "anchor") {
      const ok = st.anchor === "start" ? pos === 0 : pos === inputLen;
      if (ok) {
        stack.push(st.out);
      }
    }
  }
  return visited;
}

function hasMatch(states: readonly State[], active: Set<number>): boolean {
  for (const id of active) {
    if (states[id].kind === "match") {
      return true;
    }
  }
  return false;
}

function matchFrom(
  states: readonly State[],
  startState: number,
  input: string,
  from: number,
): number | null {
  let active = epsilonClosure(states, [startState], from, input.length);
  let longestEnd: number | null = hasMatch(states, active) ? from : null;

  for (let i = from; i < input.length && active.size > 0; i += 1) {
    const ch = input[i];
    const nextSeeds: number[] = [];
    for (const id of active) {
      const st = states[id];
      if (st.kind === "char" && st.test(ch)) {
        nextSeeds.push(st.out);
      }
    }
    active = epsilonClosure(states, nextSeeds, i + 1, input.length);
    if (hasMatch(states, active)) {
      longestEnd = i + 1;
    }
  }
  return longestEnd;
}

function findFirstFrom(
  states: readonly State[],
  startState: number,
  input: string,
  offset: number,
): MatchResult | null {
  for (let start = offset; start <= input.length; start += 1) {
    const end = matchFrom(states, startState, input, start);
    if (end !== null) {
      return { text: input.slice(start, end), start, end };
    }
  }
  return null;
}

export function compile(pattern: string): CompiledRegex {
  const ast = new Parser(pattern).parse();
  const { start, states } = new NfaBuilder().build(ast);

  return {
    pattern,
    test(input: string): boolean {
      return findFirstFrom(states, start, input, 0) !== null;
    },
    match(input: string): MatchResult | null {
      return findFirstFrom(states, start, input, 0);
    },
    findAll(input: string): MatchResult[] {
      const results: MatchResult[] = [];
      let pos = 0;
      while (pos <= input.length) {
        const found = findFirstFrom(states, start, input, pos);
        if (found === null) {
          break;
        }
        results.push(found);
        pos = found.end > found.start ? found.end : found.end + 1;
      }
      return results;
    },
  };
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
TS
