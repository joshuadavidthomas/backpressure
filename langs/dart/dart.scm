; Top-level functions, class methods, getters, setters, constructors & local functions
((function_signature
  name: (identifier) @function.name)
  .
  (function_body) @function)

((getter_signature
  name: (identifier) @function.name)
  .
  (function_body) @function)

((setter_signature
  name: (identifier) @function.name)
  .
  (function_body) @function)

((method_signature
  (function_signature
    name: (identifier) @function.name))
  .
  (function_body) @function)

((method_signature
  (getter_signature
    name: (identifier) @function.name))
  .
  (function_body) @function)

((method_signature
  (setter_signature
    name: (identifier) @function.name))
  .
  (function_body) @function)

((method_signature
  (constructor_signature
    name: (_) @function.name))
  .
  (function_body) @function)

((method_signature
  (factory_constructor_signature
    (identifier) @function.name))
  .
  (function_body) @function)

(local_function_declaration
  (lambda_expression
    parameters: (function_signature
      name: (identifier) @function.name)) @function)

; Anonymous closures
(function_expression) @lambda

; Conditionals (statements & collection-if elements)
(if_statement) @branch.if
(if_statement
  alternative: (if_statement) @branch.elif)
(if_statement
  alternative: (_) @branch.else)

(if_element) @branch.if
(if_element
  alternative: (if_element) @branch.elif)
(if_element
  alternative: (_) @branch.else)

(conditional_expression) @branch.ternary

; Switch statements & Dart 3 switch expressions
(switch_statement) @branch.switch
(switch_statement_case) @branch.arm
(switch_statement_default) @branch.arm.default

(switch_expression) @branch.switch
((switch_expression_case
  .
  (_) @_pat) @branch.arm.default
  (#eq? @_pat "_"))
(switch_expression_case) @branch.arm

; Exception handling (capture the catch block so nested control flow increments nesting)
(try_statement
  (catch_clause)
  .
  (block) @branch.catch)
(try_statement
  "on"
  _
  .
  (block) @branch.catch)

; Loops (statements & collection-for elements)
(for_statement) @loop
(for_element) @loop
(while_statement) @loop
(do_statement) @loop

; Short-circuit logical operators
(logical_and_expression) @logical.and
(logical_or_expression) @logical.or

; Exits & labeled jumps
(return_statement) @exit
(throw_expression) @exit
(rethrow_expression) @exit
(break_statement
  (identifier)) @jump.labeled
(continue_statement
  (identifier)) @jump.labeled

; Tests (package:test / flutter_test: test, testWidgets, group)
((expression_statement
  (identifier) @_test_fn
  (selector
    (argument_part))) @test
  (#match? @_test_fn "^(test|testWidgets)$"))

; Comments
(comment) @comment
(documentation_comment) @comment
