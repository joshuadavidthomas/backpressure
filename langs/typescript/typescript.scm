; Named functions and methods
(function_declaration
  name: (identifier) @function.name) @function

(generator_function_declaration
  name: (identifier) @function.name) @function

(method_definition
  name: (_) @function.name) @function

(variable_declarator
  name: (identifier) @function.name
  value: (arrow_function) @function)

(variable_declarator
  name: (identifier) @function.name
  value: (function_expression) @function)

(variable_declarator
  name: (identifier) @function.name
  value: (generator_function) @function)

(public_field_definition
  name: (_) @function.name
  value: (arrow_function) @function)

(public_field_definition
  name: (_) @function.name
  value: (function_expression) @function)

(public_field_definition
  name: (_) @function.name
  value: (generator_function) @function)

; Anonymous closures
(arrow_function) @lambda
(function_expression) @lambda
(generator_function) @lambda

; Conditionals
(if_statement) @branch.if
(else_clause
  (if_statement) @branch.elif)
(else_clause) @branch.else
(ternary_expression) @branch.ternary

; Switch
(switch_statement) @branch.switch
(switch_case) @branch.arm
(switch_default) @branch.arm.default

; Loops
(for_statement) @loop
(for_in_statement) @loop
(while_statement) @loop
(do_statement) @loop

; Exception handling
(catch_clause) @branch.catch

; Logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits and labeled jumps
(return_statement) @exit
(throw_statement) @exit
(break_statement
  (statement_identifier)) @jump.labeled
(continue_statement
  (statement_identifier)) @jump.labeled

; Comments
(comment) @comment
