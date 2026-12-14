; Functions and lambdas
(function_definition
  name: (identifier) @function.name) @function

(lambda) @lambda

; Conditionals
(if_statement) @branch.if
(elif_clause) @branch.elif
(else_clause) @branch.else
(conditional_expression) @branch.ternary
(if_clause) @branch.if

; Match
(match_statement) @branch.switch
((case_clause
  .
  (case_pattern) @_pat
  .
  ":") @branch.arm.default
  (#eq? @_pat "_")
  (#match? @branch.arm.default "^case\\s+_\\s*:"))
(case_clause) @branch.arm

; Loops
(for_statement) @loop
(while_statement) @loop
(for_in_clause) @loop

; Exception handling
(except_clause) @branch.catch

; Logical operators
(boolean_operator
  operator: "and") @logical.and
(boolean_operator
  operator: "or") @logical.or

; Exits
(return_statement) @exit
(raise_statement) @exit

; Comments
(comment) @comment
