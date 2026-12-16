; Functions
(function_definition
  declarator: (function_declarator
    declarator: (identifier) @function.name)) @function

; Conditionals
(if_statement) @branch.if
(else_clause
  (if_statement) @branch.elif)
(else_clause) @branch.else
(conditional_expression) @branch.ternary

; Switch
(switch_statement) @branch.switch
(case_statement
  value: (_)) @branch.arm
(case_statement
  "default") @branch.arm.default

; Loops
(for_statement) @loop
(while_statement) @loop
(do_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits
(return_statement) @exit
((expression_statement
  (identifier) @_discard) @exit
  (#eq? @_discard "discard"))

; Comments
(comment) @comment
