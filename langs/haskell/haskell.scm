; Functions, top-level bindings & lambdas
(function
  name: (_) @function.name
  match: (match)) @function

(declarations
  (bind
    name: (_) @function.name
    match: (match)) @function)

(lambda) @lambda

; Conditionals
(conditional) @branch.if
(conditional
  else: (conditional) @branch.elif)
(conditional
  else: (_) @branch.else)
(multi_way_if) @branch.switch

; Case expressions & lambda-case
(case) @branch.switch
(lambda_case) @branch.switch
(lambda_cases) @branch.switch
(alternative
  pattern: (wildcard)) @branch.arm.default
(alternative) @branch.arm

; Guards in multi-way if & guarded equations
((match
  guards: (guards
    guard: (boolean
      (variable) @_g))) @branch.arm.default
  (#eq? @_g "otherwise"))
(multi_way_if
  match: (match
    guards: (guards)) @branch.arm)

; Short-circuit logical operators
((infix
  operator: (operator) @_op) @logical.and
  (#eq? @_op "&&"))
((infix
  operator: (operator) @_op) @logical.or
  (#eq? @_op "||"))

; Tests (HUnit / QuickCheck naming conventions)
((function
  name: (variable) @_test_name
  match: (match)) @test
  (#match? @_test_name "^(test_|prop_)"))

((declarations
  (bind
    name: (variable) @_test_name
    match: (match)) @test)
  (#match? @_test_name "^(test_|prop_|spec$)"))

; Comments
(comment) @comment
(haddock) @comment
