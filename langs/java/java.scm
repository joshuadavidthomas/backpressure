; Methods, constructors & lambdas
(method_declaration
  name: (identifier) @function.name
  body: (_)) @function

(constructor_declaration
  name: (identifier) @function.name
  body: (_)) @function

(compact_constructor_declaration
  name: (identifier) @function.name
  body: (_)) @function

(lambda_expression) @lambda

; Conditionals
(if_statement) @branch.if
(if_statement
  alternative: (if_statement) @branch.elif)
; A braceless `else foo();` is the statement itself. `else if` keeps `@branch.elif`,
; and an `else return;` keeps only its exit until a node can hold both roles (#130).
(if_statement
  alternative: (_) @branch.else)
(ternary_expression) @branch.ternary

; Switch
(switch_expression) @branch.switch
(switch_block_statement_group
  (switch_label
    "default")) @branch.arm.default
(switch_block_statement_group) @branch.arm
(switch_rule
  (switch_label
    "default")) @branch.arm.default
(switch_rule) @branch.arm

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_statement) @loop
(enhanced_for_statement) @loop
(while_statement) @loop
(do_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits & labeled jumps
(return_statement) @exit
(throw_statement) @exit
(break_statement
  (identifier)) @jump.labeled
(continue_statement
  (identifier)) @jump.labeled

; Comments
(line_comment) @comment
(block_comment) @comment
