; Functions & tests
(function_declaration
  name: (identifier) @function.name
  body: (_)) @function

; Conditionals
(if_expression) @branch.if
(if_statement) @branch.if
(else_clause
  alternative: (if_statement) @branch.elif)
(else_clause) @branch.else
; `if` expressions have no `else_clause`: the value after `else` is the last child.
; An `else return x` keeps only its exit until a node can hold both roles (#130).
(if_expression
  "else"
  (if_expression) @branch.elif .)
(if_expression
  "else"
  (_) @branch.else .)

; Switch
(switch_expression) @branch.switch
(switch_case
  "else") @branch.arm.default
(switch_case) @branch.arm

; Error handling
; Only the handler (the last child) is the catch branch, so branches in the
; fallible left operand don't nest under it. A handler that carries its own
; role (`return`, `if`, `switch`, a loop, `break`) would lose one of the two
; roles on that shared node (#130), so those keep the whole expression.
((catch_expression
  (_) @branch.catch .)
  (#not-match? @branch.catch "^((return|if|switch|while|for|inline|break)\\b|[A-Za-z_][A-Za-z0-9_]*\\s*:)"))
((catch_expression
  (_) @_handler .) @branch.catch
  (#match? @_handler "^((return|if|switch|while|for|inline|break)\\b|[A-Za-z_][A-Za-z0-9_]*\\s*:)"))

; Loops
(for_expression) @loop
(for_statement) @loop
(while_expression) @loop
(while_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "and") @logical.and
(binary_expression
  operator: "or") @logical.or

; Exits & labeled jumps
(return_expression) @exit
(break_expression
  (break_label)) @jump.labeled
(continue_expression
  (break_label)) @jump.labeled

; Comments
(comment) @comment
