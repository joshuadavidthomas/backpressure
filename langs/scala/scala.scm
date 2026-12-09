; Functions, methods & lambdas
(function_definition
  name: (_) @function.name) @function

(lambda_expression) @lambda

; Conditionals
(if_expression) @branch.if
(if_expression
  alternative: (if_expression) @branch.elif)
(if_expression
  alternative: (_) @branch.else)

; Pattern matching
(match_expression) @branch.switch
(match_expression
  body: (case_block
    (case_clause
      pattern: (wildcard)) @branch.arm.default))
(match_expression
  body: (case_block
    (case_clause) @branch.arm))
(match_expression
  body: (indented_cases
    (case_clause
      pattern: (wildcard)) @branch.arm.default))
(match_expression
  body: (indented_cases
    (case_clause) @branch.arm))

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_expression) @loop
(while_expression) @loop
(do_while_expression) @loop

; Short-circuit logical operators
((infix_expression
  operator: (operator_identifier) @_op) @logical.and
  (#eq? @_op "&&"))
((infix_expression
  operator: (operator_identifier) @_op) @logical.or
  (#eq? @_op "||"))

; Exits
(return_expression) @exit
(throw_expression) @exit

; Tests (JUnit/MUnit @Test & ScalaTest/MUnit test/it/property blocks)
((function_definition
  (annotation
    name: (type_identifier) @_ann)) @test
  (#eq? @_ann "Test"))

((call_expression
  function: (identifier) @_test_fn) @test
  (#match? @_test_fn "^(test|it|property)$"))

; Comments
(comment) @comment
(block_comment) @comment
