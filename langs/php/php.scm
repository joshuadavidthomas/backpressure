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
; `die()` (and some `exit(...)` forms) parse as calls to a bare name.
((function_call_expression
  function: (name) @_exit_fn) @exit
  (#match? @_exit_fn "^(?i)(die|exit)$"))
(goto_statement) @jump.labeled
; `break 1` / `continue 1` are plain jumps; only a higher level leaves outer loops.
((break_statement
  (_) @_levels) @jump.labeled
  (#not-match? @_levels "^\\(?0*1\\)?$"))
((continue_statement
  (_) @_levels) @jump.labeled
  (#not-match? @_levels "^\\(?0*1\\)?$"))

; Comments
(comment) @comment
