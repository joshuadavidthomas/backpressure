; Functions & tests
(function_declaration
  name: (identifier) @function.name
  body: (_)) @function

; Conditionals
(if_expression) @branch.if
(if_statement) @branch.if
(else_clause
  alternative: (if_statement) @branch.elif)
(else_clause) @branch.else

; Switch
(switch_expression) @branch.switch
(switch_case
  "else") @branch.arm.default
(switch_case) @branch.arm

; Error handling
(catch_expression) @branch.catch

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
(break_expression
  (break_label)) @jump.labeled

; Comments
(comment) @comment
