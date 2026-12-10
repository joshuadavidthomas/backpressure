import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { compile, findAll, match, test } from "../src/ere.ts";

describe("literals, dot, and escapes", () => {
  it("matches plain literals", () => {
    assert.equal(test("hello", "say hello world"), true);
    assert.equal(test("hello", "helo"), false);
    assert.deepEqual(match("cat", "concatenate"), { text: "cat", start: 3, end: 6 });
  });

  it("treats dot as any character except newline", () => {
    assert.equal(test("a.c", "abc"), true);
    assert.equal(test("a.c", "a-c"), true);
    assert.equal(test("a.c", "a\nc"), false);
  });

  it("handles escaped metacharacters", () => {
    assert.equal(test("a\\.b", "a.b"), true);
    assert.equal(test("a\\.b", "axb"), false);
    assert.equal(test("a\\+b\\*c\\?", "a+b*c?"), true);
    assert.equal(test("\\(x\\)\\|y", "(x)|y"), true);
    assert.equal(test("a\\\\b", "a\\b"), true);
  });
});

describe("anchors", () => {
  it("matches start and end anchors", () => {
    assert.equal(test("^abc", "abcdef"), true);
    assert.equal(test("^abc", "xabc"), false);
    assert.equal(test("def$", "abcdef"), true);
    assert.equal(test("def$", "defx"), false);
    assert.equal(test("^exact$", "exact"), true);
    assert.equal(test("^exact$", "exact!"), false);
    assert.deepEqual(match("^$", ""), { text: "", start: 0, end: 0 });
  });
});

describe("character classes and POSIX classes", () => {
  it("matches explicit chars, ranges, and negation", () => {
    assert.equal(test("^[a-z]+$", "hello"), true);
    assert.equal(test("^[a-z]+$", "Hello"), false);
    assert.equal(test("^[^0-9]+$", "abc-_"), true);
    assert.equal(test("^[^0-9]+$", "ab3c"), false);
    assert.equal(test("^[]a]+$", "]a]"), true);
    assert.equal(test("^[-a]+$", "-a-"), true);
    assert.equal(test("^[a-]+$", "a-a"), true);
  });

  it("supports POSIX character classes inside brackets", () => {
    assert.equal(test("^[[:digit:]]+$", "0123456789"), true);
    assert.equal(test("^[[:digit:]]+$", "12a"), false);
    assert.equal(test("^[[:alpha:]][[:alnum:]_]*$", "var_123"), true);
    assert.equal(test("^[[:lower:]]+[[:space:]]+[[:upper:]]+$", "abc   XYZ"), true);
    assert.equal(test("^[^[:digit:]]+$", "abc!"), true);
    assert.equal(test("^[^[:digit:]]+$", "abc9"), false);
  });
});

describe("quantifiers", () => {
  it("handles *, +, and ?", () => {
    assert.equal(test("^ab*c$", "ac"), true);
    assert.equal(test("^ab*c$", "abbbc"), true);
    assert.equal(test("^ab+c$", "ac"), false);
    assert.equal(test("^ab+c$", "abc"), true);
    assert.equal(test("^colou?r$", "color"), true);
    assert.equal(test("^colou?r$", "colour"), true);
    assert.equal(test("^colou?r$", "colouur"), false);
  });

  it("handles bounded repetitions {m}, {m,}, {m,n}", () => {
    assert.equal(test("^a{3}$", "aaa"), true);
    assert.equal(test("^a{3}$", "aa"), false);
    assert.equal(test("^a{3}$", "aaaa"), false);
    assert.equal(test("^a{2,}$", "a"), false);
    assert.equal(test("^a{2,}$", "aa"), true);
    assert.equal(test("^a{2,}$", "aaaaa"), true);
    assert.equal(test("^a{2,4}$", "a"), false);
    assert.equal(test("^a{2,4}$", "aa"), true);
    assert.equal(test("^a{2,4}$", "aaaa"), true);
    assert.equal(test("^a{2,4}$", "aaaaa"), false);
    assert.equal(test("^[0-9]{4}-[0-9]{2}-[0-9]{2}$", "2026-12-10"), true);
  });
});

describe("grouping, alternation, and leftmost-longest POSIX semantics", () => {
  it("supports grouping and alternation", () => {
    assert.equal(test("^(cat|dog)s?$", "cats"), true);
    assert.equal(test("^(cat|dog)s?$", "dog"), true);
    assert.equal(test("^(cat|dog)s?$", "bird"), false);
    assert.equal(test("^((ab|cd)+)$", "abcdab"), true);
  });

  it("chooses leftmost, then longest match across alternations", () => {
    // Unlike Perl/JS first-branch matching, POSIX ERE picks the longest match at the earliest start.
    assert.deepEqual(match("a|ab", "ab"), { text: "ab", start: 0, end: 2 });
    assert.deepEqual(match("foo|foobar", "xx foobar yy"), {
      text: "foobar",
      start: 3,
      end: 9,
    });
    assert.deepEqual(match("(a|ab)(c|bc)", "abc"), { text: "abc", start: 0, end: 3 });
  });

  it("handles empty alternatives and nested quantifiers", () => {
    assert.equal(test("^(a|)$", ""), true);
    assert.equal(test("^(a|)$", "a"), true);
    assert.equal(test("^(a|b){2,3}$", "aba"), true);
    assert.equal(test("^(a*)*b$", "aaaaaaaaaaaaaab"), true);
  });

  it("avoids catastrophic backtracking on pathological patterns", () => {
    const input = "a".repeat(25);
    const re = compile("^a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?aaaaaaaaaaaaaaaaaaaaaaaaa$");
    assert.equal(re.test(input), true);
    assert.equal(re.test("a".repeat(24)), false);
  });
});

describe("findAll", () => {
  it("finds all non-overlapping leftmost-longest matches", () => {
    assert.deepEqual(findAll("[[:digit:]]+", "a12 b345 c6"), [
      { text: "12", start: 1, end: 3 },
      { text: "345", start: 5, end: 8 },
      { text: "6", start: 10, end: 11 },
    ]);
  });

  it("handles zero-length matches without infinite loops", () => {
    const matches = findAll("a*", "bab");
    assert.deepEqual(matches, [
      { text: "", start: 0, end: 0 },
      { text: "a", start: 1, end: 2 },
      { text: "", start: 2, end: 2 },
      { text: "", start: 3, end: 3 },
    ]);
  });
});

describe("pattern validation", () => {
  for (const invalid of [
    "(abc",
    "abc)",
    "[abc",
    "abc\\",
    "*abc",
    "+abc",
    "?abc",
    "{2}abc",
    "a{3,1}",
    "a{2,x}",
    "a{2",
    "a{,3}",
    "[[:bogus:]]",
  ]) {
    it(`rejects invalid pattern: ${invalid}`, () => {
      assert.throws(() => compile(invalid));
    });
  }
});
