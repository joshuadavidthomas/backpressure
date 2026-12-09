; Functions and methods
(function_declaration
  name: (identifier) @function.name) @function

(method_declaration
  name: (field_identifier) @function.name) @function

(func_literal) @lambda

; Conditionals
(if_statement) @branch.if
(if_statement
  alternative: (if_statement) @branch.elif)
(if_statement
  alternative: (block) @branch.else)

; Switch and select
(expression_switch_statement) @branch.switch
(type_switch_statement) @branch.switch
(select_statement) @branch.switch
(expression_case) @branch.arm
(type_case) @branch.arm
(communication_case) @branch.arm
(default_case) @branch.arm.default

; Loops
(for_statement) @loop

; Logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits and labeled jumps
(return_statement) @exit
(break_statement
  (label_name)) @jump.labeled
(continue_statement
  (label_name)) @jump.labeled
(goto_statement) @jump.labeled

; Tests (go test conventions)
(function_declaration
  name: (identifier) @_test_name
  (#match? @_test_name "^(Test|Benchmark|Fuzz|Example)")) @test

; Comments
(comment) @comment
