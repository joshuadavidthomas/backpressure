; Functions & tests
(function_declaration
  name: (identifier) @function.name
  body: (_)) @function

; Test blocks run as functions. A named test (`test "adds things"`) is named after its
; string without the quotes, a doctest (`test add`) after the declaration it tests,
; and a bare `test { ... }` or `test "" { ... }` is `<anonymous>`.
(test_declaration
  (block)) @function

(test_declaration
  (string
    (string_content) @function.name)
  (block)) @function

(test_declaration
  (identifier) @function.name
  (block)) @function

; Conditionals
(if_expression) @branch.if
(if_statement) @branch.if
(else_clause
  alternative: (if_statement) @branch.elif)
(else_clause) @branch.else
; `if` expressions have no `else_clause`: the value after `else` is the last child.
; An `else return x` is both the `else` branch and its exit.
(if_expression
  "else"
  (if_expression) @branch.elif .)
(if_expression
  "else"
  (_) @branch.else .)

; Switch
(switch_expression) @branch.switch
(switch_case
  "else") @branch.arm.default
(switch_case) @branch.arm

; Error handling
; Every `catch` is a branch, even a value-only `x catch default`: `catch` is Zig's
; error-handling construct, unlike the `orelse` value fallback, which isn't captured.
; Only the handler (the last child) is the catch branch, so branches in the
; fallible left operand don't nest under it. A handler that is itself a
; construct (`catch return x`, `catch if ...`) holds both roles.
(catch_expression
  (_) @branch.catch .)

; Loops
(for_expression) @loop
(for_statement) @loop
(while_expression) @loop
(while_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "and") @logical.and
(binary_expression
  operator: "or") @logical.or

; Exits & labeled jumps
(return_expression) @exit
((builtin_function
  (builtin_identifier) @_exit_fn) @exit
  (#eq? @_exit_fn "@panic"))
; `unreachable` is an anonymous token, so its parent is captured where that parent has no
; other role: a statement, or the fallback of `orelse` / `catch`. An `if (c) unreachable` or
; `=> unreachable` body shares its node with the branch and is not counted.
(expression_statement
  "unreachable") @exit
(binary_expression
  operator: "orelse"
  "unreachable" .) @exit
(catch_expression
  "unreachable" .) @exit
(break_expression
  (break_label)) @jump.labeled
(continue_expression
  (break_label)) @jump.labeled

; Comments
(comment) @comment
