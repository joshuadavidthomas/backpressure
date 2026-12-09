; Functions and initializers
(function_declaration
  name: (simple_identifier) @function.name) @function

(init_declaration
  name: "init" @function.name) @function

; Anonymous closures
(lambda_literal) @lambda

; Conditionals
(if_statement) @branch.if
(if_statement
  (else)
  .
  (if_statement) @branch.elif)
(if_statement
  (else) @branch.else
  .
  (statements))
(guard_statement) @branch.if
(ternary_expression) @branch.ternary

; Switch
(switch_statement) @branch.switch
(switch_entry
  (default_keyword)) @branch.arm.default
(switch_entry) @branch.arm

; Loops
(for_statement) @loop
(while_statement) @loop
(repeat_while_statement) @loop

; Exception handling
(catch_block) @branch.catch

; Logical operators
(conjunction_expression) @logical.and
(disjunction_expression) @logical.or

; Exits
((control_transfer_statement) @exit
  (#match? @exit "^(return|throw)\\b"))

; Tests (XCTest naming and Swift Testing @Test attribute)
(function_declaration
  name: (simple_identifier) @_test_name
  (#match? @_test_name "^test")) @test

(function_declaration
  (modifiers
    (attribute) @_attr)
  (#match? @_attr "@Test\\b")) @test

; Comments
(comment) @comment
(multiline_comment) @comment
