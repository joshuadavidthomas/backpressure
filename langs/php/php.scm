; Functions, methods & closures
(function_definition
  name: (name) @function.name) @function

(method_declaration
  name: (name) @function.name
  body: (compound_statement)) @function

(anonymous_function) @lambda
(arrow_function) @lambda

; Conditionals
(if_statement) @branch.if
(else_if_clause) @branch.elif
(else_clause
  body: (if_statement) @branch.elif)
(else_clause) @branch.else
(conditional_expression) @branch.ternary

; Switch & match
(switch_statement) @branch.switch
(case_statement) @branch.arm
(default_statement) @branch.arm.default

(match_expression) @branch.switch
(match_conditional_expression) @branch.arm
(match_default_expression) @branch.arm.default

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_statement) @loop
(foreach_statement) @loop
(while_statement) @loop
(do_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "and") @logical.and
(binary_expression
  operator: "||") @logical.or
(binary_expression
  operator: "or") @logical.or

; Exits & labeled/numeric jumps
(return_statement) @exit
(throw_expression) @exit
(exit_statement) @exit
(goto_statement) @jump.labeled
(break_statement
  (_)) @jump.labeled
(continue_statement
  (_)) @jump.labeled

; Tests (PHPUnit naming, #[Test] attribute & Pest)
((method_declaration
  name: (name) @_test_name
  body: (compound_statement)) @test
  (#match? @_test_name "^test"))

((method_declaration
  attributes: (attribute_list
    (attribute_group
      (attribute
        (name) @_attr)))
  body: (compound_statement)) @test
  (#eq? @_attr "Test"))

((function_call_expression
  function: (name) @_test_fn) @test
  (#match? @_test_fn "^(test|it)$"))

; Comments
(comment) @comment
