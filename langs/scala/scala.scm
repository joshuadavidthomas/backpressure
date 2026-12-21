; Functions, methods & lambdas
(function_definition
  name: (_) @function.name) @function

(lambda_expression) @lambda

; Conditionals
(if_expression) @branch.if
(if_expression
  alternative: (if_expression) @branch.elif)
(if_expression
  alternative: (_) @branch.else)

; Pattern matching
(match_expression) @branch.switch
; `case _ if cond =>` is a guarded arm, not the default.
(match_expression
  body: (case_block
    ((case_clause
      pattern: (wildcard)) @branch.arm.default
      (#not-match? @branch.arm.default "^case\\s+_\\s+if\\b"))))
(match_expression
  body: (case_block
    (case_clause) @branch.arm))
(match_expression
  body: (indented_cases
    ((case_clause
      pattern: (wildcard)) @branch.arm.default
      (#not-match? @branch.arm.default "^case\\s+_\\s+if\\b"))))
(match_expression
  body: (indented_cases
    (case_clause) @branch.arm))

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_expression) @loop
(while_expression) @loop
(do_while_expression) @loop

; Short-circuit logical operators
((infix_expression
  operator: (operator_identifier) @_op) @logical.and
  (#eq? @_op "&&"))
((infix_expression
  operator: (operator_identifier) @_op) @logical.or
  (#eq? @_op "||"))

; Exits
(return_expression) @exit
(throw_expression) @exit

; Comments
(comment) @comment
(block_comment) @comment
