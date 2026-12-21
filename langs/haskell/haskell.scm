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
; `_ | cond -> ...` is a guarded arm; `_ -> ...` and `_ | otherwise -> ...` are defaults.
(alternative
  pattern: (wildcard)
  match: (match !guards)) @branch.arm.default
((alternative
  pattern: (wildcard)
  match: (match
    guards: (guards
      .
      guard: (boolean
        (variable) @_g)
      .))) @branch.arm.default
  (#eq? @_g "otherwise"))
(alternative) @branch.arm

; Guards in multi-way if & guarded equations: each conditional guard of a
; function or binding is a branch, and `otherwise` is the default.
(function
  match: (match
    guards: (guards)) @branch.if)
(bind
  match: (match
    guards: (guards)) @branch.if)
((match
  guards: (guards
    guard: (boolean
      (variable) @_g))) @branch.arm.default
  (#eq? @_g "otherwise"))
(multi_way_if
  match: (match
    guards: (guards)) @branch.arm)

; List comprehensions: each generator is a loop and each filter a branch.
; `boolean` is shared with guards, so filters are anchored under `qualifiers`;
; `let`, `then` (transform), and `then group` qualifiers aren't captured.
(generator) @loop
(qualifiers
  (boolean) @branch.if)

; Short-circuit logical operators
((infix
  operator: (operator) @_op) @logical.and
  (#eq? @_op "&&"))
((infix
  operator: (operator) @_op) @logical.or
  (#eq? @_op "||"))

; Comments
(comment) @comment
(haddock) @comment
