; Procedures & anonymous procedures
(procedure_declaration
  (identifier) @function.name
  (procedure
    (block)) @function)

(procedure
  (block)) @lambda

; Conditionals
(if_statement) @branch.if
(else_if_clause) @branch.elif
(when_statement) @branch.if
(else_when_clause) @branch.elif
(else_clause) @branch.else
(ternary_expression) @branch.ternary

; Switch
(switch_statement) @branch.switch
(switch_case
  "case"
  .
  ":") @branch.arm.default
(switch_case) @branch.arm

; Loops
(for_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or
; `x or_else y` is a value fallback (like `??`), not a logical operator.

; Exits & labeled jumps
(return_statement) @exit
; `x or_return` is conditional propagation (like Rust's `?`), not an exit.
(break_statement
  (identifier)) @jump.labeled
(continue_statement
  (identifier)) @jump.labeled

; Comments
(comment) @comment
(block_comment) @comment
