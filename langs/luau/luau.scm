; Functions & lambdas
(function_declaration
  name: (_) @function.name) @function

; Lua assigns values to names by position, so only a function in the first
; value slot takes the first name; later slots fall back to `@lambda`.
(assignment_statement
  (variable_list
    .
    name: (_) @function.name)
  (expression_list
    .
    value: (function_definition) @function))

(function_definition) @lambda

; Conditionals
(if_statement) @branch.if
(elseif_statement) @branch.elif
(else_statement) @branch.else
(if_expression) @branch.if
(elseif_clause) @branch.elif
(else_clause) @branch.else

; Loops
(for_statement) @loop
(while_statement) @loop
(repeat_statement) @loop

; Short-circuit logical operators
(binary_expression
  "and") @logical.and
(binary_expression
  "or") @logical.or

; Exits
(return_statement) @exit

; Comments
(comment) @comment
