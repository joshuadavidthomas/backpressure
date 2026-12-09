; Exact Contract (.contract) complexity query for backpressure (bp)

; Named units: components (view tree), pure functions, actions, and derives.
; Actions and derives nested inside a component are measured independently so
; a component's score reflects its view complexity without double-counting.
(component_declaration
  name: (identifier) @function.name) @function

(function_declaration
  name: (identifier) @function.name) @function

(action_declaration
  name: (identifier) @function.name) @function

(derive_declaration
  name: (identifier) @function.name) @function

; Inline arrow functions
(arrow_function) @lambda

; Action/statement conditionals
(if_statement) @branch.if
(else_if_statement
  (if_statement) @branch.elif)
(else_if_statement) @branch.else
(else_statement) @branch.else

; View conditionals
(view_if) @branch.if
(view_else_if
  (view_if) @branch.elif)
(view_else_if) @branch.else
(view_else) @branch.else

; Ternary expressions
(ternary_expression) @branch.ternary

; Match statements, view matches, and match expressions
(match_statement) @branch.switch
(match_case_statement) @branch.arm
(match_else_statement) @branch.arm.default

(view_match) @branch.switch
(view_match_case) @branch.arm
(view_match_else) @branch.arm.default

(match_expression) @branch.switch
(match_arm) @branch.arm

; View loops
(view_for) @loop

; Logical operators
(binary_expression
  operator: "and") @logical.and
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "or") @logical.or
(binary_expression
  operator: "||") @logical.or

; Tests
(test_declaration) @test

; Comments
(comment) @comment
