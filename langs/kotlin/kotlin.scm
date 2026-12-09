; Functions, constructors & lambdas
(function_declaration
  name: (identifier) @function.name
  (function_body)) @function

(secondary_constructor
  "constructor" @function.name
  (block)) @function

(lambda_literal) @lambda
(anonymous_function) @lambda

; Conditionals
(if_expression) @branch.if
(if_expression
  "else"
  .
  (if_expression) @branch.elif)
(if_expression
  "else"
  .
  (_) @branch.else)

; When expressions
(when_expression) @branch.switch
(when_entry
  "else") @branch.arm.default
(when_entry) @branch.arm

; Exception handling
(catch_block) @branch.catch

; Loops
(for_statement) @loop
(while_statement) @loop
(do_while_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits
(return_expression) @exit
(throw_expression) @exit

; Tests (JUnit / kotlin.test @Test)
((function_declaration
  (modifiers
    (annotation
      (user_type
        (identifier) @_ann)))
  (function_body)) @test
  (#eq? @_ann "Test"))

; Comments
(line_comment) @comment
(block_comment) @comment
