; Functions & methods
(function_definition
  declarator: (function_declarator
    declarator: (identifier) @function.name)) @function

(function_definition
  declarator: (function_declarator
    declarator: (field_identifier) @function.name)) @function

(function_definition
  declarator: (function_declarator
    declarator: (qualified_identifier
      name: (identifier) @function.name))) @function

(function_definition
  declarator: (pointer_declarator
    declarator: (function_declarator
      declarator: (identifier) @function.name))) @function

(lambda_expression) @lambda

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

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_statement) @loop
(for_range_loop) @loop
(while_statement) @loop
(do_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits & jumps
(return_statement) @exit
(throw_statement) @exit
(goto_statement) @jump.labeled

; Comments
(comment) @comment
