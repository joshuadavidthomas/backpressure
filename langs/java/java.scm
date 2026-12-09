; Methods, constructors & lambdas
(method_declaration
  name: (identifier) @function.name) @function

(constructor_declaration
  name: (identifier) @function.name) @function

(lambda_expression) @lambda

; Conditionals
(if_statement) @branch.if
(if_statement
  alternative: (if_statement) @branch.elif)
(if_statement
  alternative: (block) @branch.else)
(ternary_expression) @branch.ternary

; Switch
(switch_expression) @branch.switch
(switch_block_statement_group) @branch.arm
(switch_rule) @branch.arm

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_statement) @loop
(enhanced_for_statement) @loop
(while_statement) @loop
(do_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits & labeled jumps
(return_statement) @exit
(throw_statement) @exit
(break_statement
  (identifier)) @jump.labeled
(continue_statement
  (identifier)) @jump.labeled

; Tests (JUnit @Test)
((method_declaration
  (modifiers
    (marker_annotation
      name: (identifier) @_ann))) @test
  (#eq? @_ann "Test"))

; Comments
(line_comment) @comment
(block_comment) @comment
