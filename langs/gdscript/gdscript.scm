; Functions, constructors, property accessors & lambdas
(function_definition
  name: (name) @function.name
  body: (body)) @function

(constructor_definition
  "_init" @function.name
  body: (body)) @function

(variable_statement
  name: (name) @function.name
  setget: (setget
    set: (set_body
      body: (body)) @function))

(variable_statement
  name: (name) @function.name
  setget: (setget
    get: (get_body
      body: (body)) @function))

(lambda) @lambda

; Conditionals
(if_statement) @branch.if
(elif_clause) @branch.elif
(else_clause) @branch.else
(conditional_expression) @branch.ternary

; Match
(match_statement) @branch.switch
((pattern_section
  .
  (identifier) @_pat
  .
  ":") @branch.arm.default
  (#eq? @_pat "_"))
(pattern_section) @branch.arm
(pattern_guard) @branch.if

; Loops
(for_statement) @loop
(while_statement) @loop

; Logical operators
(binary_operator
  op: "and") @logical.and
(binary_operator
  op: "&&") @logical.and
(binary_operator
  op: "or") @logical.or
(binary_operator
  op: "||") @logical.or

; Exits
(return_statement) @exit

; Comments
(comment) @comment
(region_start) @comment
(region_end) @comment
