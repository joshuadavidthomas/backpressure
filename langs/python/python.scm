; Functions and lambdas
(function_definition
  name: (identifier) @function.name) @function

(lambda) @lambda

; A lambda bound at module or class scope is a function named after the variable;
; one bound inside a function stays a lambda of that function. A tuple assignment
; (`a, b = lambda: 1, lambda: 2`) can't pair names with values, so its lambdas are
; reported as `<anonymous>`.
(module
  (expression_statement
    (assignment
      left: (identifier) @function.name
      right: (lambda) @function)))

(class_definition
  body: (block
    (expression_statement
      (assignment
        left: (identifier) @function.name
        right: (lambda) @function))))

(module
  (expression_statement
    (assignment
      right: (expression_list
        (lambda) @function))))

(class_definition
  body: (block
    (expression_statement
      (assignment
        right: (expression_list
          (lambda) @function)))))

; Conditionals
(if_statement) @branch.if
(elif_clause) @branch.elif
(else_clause) @branch.else
(conditional_expression) @branch.ternary
(if_clause) @branch.if

; Match
(match_statement) @branch.switch
((case_clause
  .
  (case_pattern) @_pat
  .
  ":") @branch.arm.default
  (#eq? @_pat "_")
  (#match? @branch.arm.default "^case\\s+_\\s*:"))
(case_clause) @branch.arm

; Loops
(for_statement) @loop
(while_statement) @loop
(for_in_clause) @loop

; Exception handling
(except_clause) @branch.catch

; Logical operators
(boolean_operator
  operator: "and") @logical.and
(boolean_operator
  operator: "or") @logical.or

; Exits
(return_statement) @exit
(raise_statement) @exit

; Comments
(comment) @comment
