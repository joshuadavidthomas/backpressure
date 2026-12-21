; Functions and lambdas
(function_item
  name: (identifier) @function.name) @function

(closure_expression) @lambda

; Conditionals
(if_expression) @branch.if
(else_clause
  (if_expression) @branch.elif)
(else_clause) @branch.else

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

; Exits and labeled jumps
(return_expression) @exit
(break_expression
  (label)) @jump.labeled
(continue_expression
  (label)) @jump.labeled

; Comments
(line_comment) @comment
(block_comment) @comment
