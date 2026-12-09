; Functions & lambdas
(function_declaration
  name: (identifier) @function.name
  body: (function_body)) @function

(lambda_expression) @lambda

; Conditionals
(if_expression) @branch.if
(if_expression
  alternative: (if_expression) @branch.elif)
(if_expression
  alternative: (block) @branch.else)
(let_declaration
  else: (else_clause) @branch.if)

; Pattern matching
(match_expression) @branch.switch
(match_expression
  body: (match_body
    (match_arm
      pattern: (wildcard_pattern)) @branch.arm.default))
(match_expression
  body: (match_body
    (match_arm) @branch.arm))

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_statement) @loop
(while_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits
(return_expression) @exit
(throw_expression) @exit

; Tests
(test_declaration) @test
(testset_declaration) @test.scope

; Comments
(comment) @comment
(block_comment) @comment
