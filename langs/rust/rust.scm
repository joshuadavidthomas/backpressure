; Functions and lambdas
(function_item
  name: (identifier) @function.name) @function

(closure_expression) @lambda

; A closure bound by a `static` or `const` item at module, `impl`, or `trait` scope
; is a function named after the item; one bound inside a function stays a lambda of
; that function.
(source_file
  [
    (static_item
      name: (identifier) @function.name
      value: (closure_expression) @function)
    (const_item
      name: (identifier) @function.name
      value: (closure_expression) @function)
  ])

(declaration_list
  [
    (static_item
      name: (identifier) @function.name
      value: (closure_expression) @function)
    (const_item
      name: (identifier) @function.name
      value: (closure_expression) @function)
  ])

; Conditionals
(if_expression) @branch.if
(else_clause
  (if_expression) @branch.elif)
(else_clause) @branch.else
; `let PAT = value else { ... };` diverges when the pattern doesn't match.
(let_declaration
  alternative: (block) @branch.if)

; Match
(match_expression) @branch.switch
; `_ if cond =>` is a guarded arm, not the default.
(match_arm
  pattern: (match_pattern "_" !condition)) @branch.arm.default
(match_arm) @branch.arm

; Loops
(for_expression) @loop
(while_expression) @loop
(loop_expression) @loop

; Logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or
; A `let` chain is one flat node: the chain scores the first `&&`, and each
; operand after a later `&&` scores another, continuing the same sequence.
(let_chain) @logical.and
(let_chain
  "&&"
  "&&" .
  (_) @logical.and)

; Exits and labeled jumps
(return_expression) @exit
; Never-returning unqualified macros (`std::panic!` is not counted).
((macro_invocation
  macro: (identifier) @_exit_macro) @exit
  (#any-of? @_exit_macro "panic" "unreachable" "todo" "unimplemented"))
(break_expression
  (label)) @jump.labeled
(continue_expression
  (label)) @jump.labeled

; Comments
(line_comment) @comment
(block_comment) @comment
