# POSIX Extended Regular Expression Engine

Implement a POSIX Extended Regular Expression (ERE) compiler and matcher in `/app/src/ere.ts` without delegating to JavaScript's built-in `RegExp`.

## Requirements

Keep the exported API in `/app/src/ere.ts` (`MatchResult`, `CompiledRegex`, `compile`, `test`, `match`, `findAll`) and satisfy all tests in `/app/tests/ere.test.ts`:

- Syntax: literals, `.` (any character except `\n`), `^` and `$` anchors (start/end of string), backslash escapes (`\.`, `\*`, `\\`, `\+`, `\?`, `\(`, `\)`, `\[`, `\]`, `\{`, `\}`, `\|`, `\^`, `\$`), grouping `(...)`, and alternation `|`.
- Bracket expressions: `[abc]`, ranges `[a-z]`, negation `[^...]`, literal `]` as first item, literal `-` at start/end, and POSIX classes `[:digit:]`, `[:alpha:]`, `[:alnum:]`, `[:space:]`, `[:lower:]`, `[:upper:]`.
- Quantifiers: `*`, `+`, `?`, `{m}`, `{m,}`, `{m,n}`.
- Semantics: POSIX ERE leftmost-longest match (`match` returns `{ text, start, end }` or `null`); `findAll` returns non-overlapping matches left-to-right (advancing past zero-length matches without looping).
- Validation: `compile` throws an `Error` on malformed patterns (unclosed `(`, unmatched `)`, unclosed `[`, trailing `\`, quantifier with no preceding atom, invalid `{m,n}` where `m > n` or unclosed `{`).
- Do not use `new RegExp` or regex literals anywhere in `/app/src/`.

Do not modify `/app/tests/ere.test.ts`. Verify with `tsc --noEmit && node --test tests/ere.test.ts`.
