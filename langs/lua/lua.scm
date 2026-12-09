; Functions & lambdas
(function_declaration
  name: (_) @function.name) @function

(assignment_statement
  (variable_list
    name: (_) @function.name)
  (expression_list
    value: (function_definition) @function))

(function_definition) @lambda

; Conditionals
(if_statement) @branch.if
(elseif_statement) @branch.elif
(else_statement) @branch.else

; Loops
(for_statement) @loop
(while_statement) @loop
(repeat_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "and") @logical.and
(binary_expression
  operator: "or") @logical.or

; Exits & jumps
(return_statement) @exit
(goto_statement) @jump.labeled

; Tests (Busted / plenary.nvim & LuaUnit)
((function_call
  name: (identifier) @_test_fn) @test
  (#match? @_test_fn "^(it|test)$"))

((function_declaration
  name: (identifier) @_test_name) @test
  (#match? @_test_name "^test_"))

; Comments
(comment) @comment
