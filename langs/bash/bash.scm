; Functions
(function_definition
  name: (word) @function.name) @function

; Conditionals
(if_statement) @branch.if
(elif_clause) @branch.elif
(else_clause) @branch.else
(ternary_expression) @branch.ternary

; Case
(case_statement) @branch.switch
((case_item
  value: (_) @_pat) @branch.arm.default
  (#eq? @_pat "*"))
(case_item) @branch.arm

; Loops
(for_statement) @loop
(c_style_for_statement) @loop
(while_statement) @loop

; Short-circuit logical operators
(list
  "&&") @logical.and
(list
  "||") @logical.or
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or
(binary_expression
  operator: "-a") @logical.and
(binary_expression
  operator: "-o") @logical.or

; Exits
((command
  name: (command_name
    (word) @_cmd)) @exit
  (#match? @_cmd "^(return|exit)$"))

; Multi-level jumps: `break 2` / `continue 2` leave enclosing loops too.
((command
  name: (command_name
    (word) @_cmd)
  argument: (number) @_levels) @jump.labeled
  (#match? @_cmd "^(break|continue)$")
  (#not-match? @_levels "^0*1$"))

; Comments
(comment) @comment
