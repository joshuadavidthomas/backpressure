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
(match_arm
  pattern: (match_pattern "_")) @branch.arm.default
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

; Tests
((attribute_item) @_attr
  .
  (function_item) @test
  (#match? @_attr "\\btest\\b"))

((attribute_item) @_attr
  .
  (mod_item) @test.scope
  (#match? @_attr "cfg\\s*\\(\\s*test\\s*\\)"))

; Comments
(line_comment) @comment
(block_comment) @comment
