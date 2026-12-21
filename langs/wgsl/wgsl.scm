; Functions
(function_decl
  (function_header
    name: (identifier) @function.name)) @function

; Conditionals
(if_statement) @branch.if
(else_if_clause) @branch.elif
(else_clause) @branch.else
; `break if cond;` (in a `continuing` block) leaves the loop when `cond` holds.
(break_if_statement) @branch.if

; Switch
(switch_statement) @branch.switch
(default_alone_clause) @branch.arm.default
(case_clause
  (case_selector "default")) @branch.arm.default
(case_clause) @branch.arm

; Loops
(for_statement) @loop
(while_statement) @loop
(loop_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits
(return_statement) @exit
(discard_statement) @exit

; Comments
(line_comment) @comment
(block_comment) @comment
