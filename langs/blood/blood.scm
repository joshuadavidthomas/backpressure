; Functions, methods, tests, and lambdas
; `field('name', $._bare_path)` repeats `name` on every dotted segment, so anchor
; the final identifier before the parameter list to capture `is_ok` in `fn std.Result.is_ok`.
; Require a non-attribute body to skip bodyless `trait`/`service` signatures and
; `= @intrinsic(...)` declarations.
((fn_item
  [(identifier) (raw_identifier)] @function.name
  .
  [(line_comment) (doc_comment)]*
  .
  [(type_parameters) (parameters)]
  body: (_) @_body) @function
  (#not-match? @_body "^@"))

; Executable `test` and `prop` blocks are functions named after their string literal.
(test_item
  body: (block)) @function

(test_item
  name: (string
    .
    (string_content) @function.name
    .)
  body: (block)) @function

((test_item
  name: (string) @function.name
  body: (block)) @function
  (#not-match? @function.name "^\"\\s*\"$"))

; Pipe closures, brace closures (`{ x => ... }`), and trailing block calls (`f() { ... }`).
; Note: the pinned grammar still parses `f()\n{ ... }` as `call_block_expr` across a newline.
(closure) @lambda
(block
  "=>") @lambda
(call_block_expr
  body: (block) @lambda)

; A closure bound by a `const` item outside any function (or a `service`/`layer` `let` member)
; is a function named after the binding; one bound inside a function stays a lambda.
((const_item
  [(identifier) (raw_identifier)] @function.name
  .
  [(line_comment) (doc_comment)]*
  .
  ":"
  value: (closure) @function)
  (#set! function.scope "outer"))

((const_item
  [(identifier) (raw_identifier)] @function.name
  .
  [(line_comment) (doc_comment)]*
  .
  ":"
  value: (block
    "=>") @function)
  (#set! function.scope "outer"))

(let_member
  name: [(identifier) (raw_identifier)] @function.name
  value: (closure) @function)

(let_member
  name: [(identifier) (raw_identifier)] @function.name
  value: (block
    "=>") @function)

; Conditionals
(if_expr) @branch.if
(if_expr
  "else"
  (if_expr) @branch.elif .)
(if_expr
  else: (block) @branch.else)
; `let PAT = value else { ... }` diverges when the pattern doesn't match.
(let_statement
  otherwise: (block) @branch.if)

; Match
(match_expr) @branch.switch
; `_ if cond =>` is a guarded arm, not the default.
((match_arm
  pattern: (primary
    (path
      .
      (path_segment
        name: (identifier) @_pat)
      .))
  !guard) @branch.arm.default
  (#eq? @_pat "_"))
(match_arm
  value: (_)) @branch.arm

; Error handling
; Each handling `catch` arm is a catch branch while keeping the protected `try` body
; or postfix operand outside catch nesting; pass-through `_ => ?` arms only propagate.
(catch_arm
  value: (_)) @branch.catch

; Loops and comprehensions
(loop_expr) @loop
(while_expr) @loop
(for_expr) @loop
(for_expr
  else: (block) @branch.else)
(comprehension
  "for" @role.marker) @loop
((comprehension
  "if" @role.marker
  filter: (_) @branch.if)
  (#set! role.wrap "true"))

; Short-circuit logical operators
(binary_expr
  "&&") @logical.and
(binary_expr
  "||") @logical.or

; Exits
(return_expr) @exit
(fail_expr) @exit

; Comments
(line_comment) @comment
(doc_comment) @comment
