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

; Tests (pytest / unittest convention)
(function_definition
  name: (identifier) @_test_name
  (#match? @_test_name "^test_")) @test

; Comments
(comment) @comment
