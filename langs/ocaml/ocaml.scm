; Functions, methods & lambdas
(let_binding
  pattern: (value_name) @function.name
  (parameter)) @function

; `let f = fun x -> ...` (optionally `let f : t = fun ...`): the `fun` is the
; function itself, so it isn't also counted as a nested lambda.
(let_binding
  pattern: (value_name) @function.name
  .
  body: (fun_expression) @function)

(let_binding
  pattern: (value_name) @function.name
  .
  type: (_)
  .
  body: (fun_expression) @function)

(let_binding
  pattern: (value_name) @function.name
  body: (function_expression)) @function

(method_definition
  (method_name) @function.name) @function

(fun_expression) @lambda

; Conditionals
(if_expression) @branch.if
(else_clause
  expression: (if_expression) @branch.elif)
(else_clause) @branch.else

; Pattern matching (`_ when cond -> ...` is a guarded arm, not the default)
(match_expression) @branch.switch
(function_expression) @branch.switch

((match_expression
  (match_case
    pattern: (_) @_pat) @branch.arm.default)
  (#eq? @_pat "_")
  (#not-match? @branch.arm.default "^_\\s+when\\b"))
(match_expression
  (match_case) @branch.arm)

((function_expression
  (match_case
    pattern: (_) @_pat) @branch.arm.default)
  (#eq? @_pat "_")
  (#not-match? @branch.arm.default "^_\\s+when\\b"))
(function_expression
  (match_case) @branch.arm)

; Exception handling
; Exception handling: each `with` case is a catch branch; the protected
; expression is not.
(try_expression
  (match_case) @branch.catch)

; Loops
(for_expression) @loop
(while_expression) @loop

; Short-circuit logical operators
(infix_expression
  operator: (and_operator)) @logical.and
(infix_expression
  operator: (or_operator)) @logical.or

; Exits
((application_expression
  function: (value_path
    .
    (value_name) @_fn)) @exit
  (#match? @_fn "^(raise|raise_notrace|failwith|invalid_arg)$"))

; Comments
(comment) @comment
