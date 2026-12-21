; Functions
(function_statement
  (function_name) @function.name) @function

(class_method_definition
  (simple_name) @function.name) @function

; Conditionals
(if_statement) @branch.if
(elseif_clause) @branch.elif
(else_clause) @branch.else

; Switch
(switch_statement) @branch.switch
((switch_clause
  (switch_clause_condition) @_cond) @branch.arm.default
  (#match? @_cond "^[dD][eE][fF][aA][uU][lL][tT]$"))
(switch_clause) @branch.arm

; Loops
(for_statement) @loop
(foreach_statement) @loop
(while_statement) @loop
(do_statement) @loop

; Error handling
(catch_clause) @branch.catch
(trap_statement) @branch.catch

; Short-circuit logical operators
(logical_expression
  "-and") @logical.and
(logical_expression
  "-or") @logical.or
(logical_argument_expression
  "-and") @logical.and
(logical_argument_expression
  "-or") @logical.or
(pipeline_chain_tail
  "&&") @logical.and
(pipeline_chain_tail
  "||") @logical.or

; Exits and labeled jumps
(flow_control_statement
  "return") @exit
(flow_control_statement
  "throw") @exit
(flow_control_statement
  "exit") @exit
(flow_control_statement
  "break"
  (label_expression)) @jump.labeled
(flow_control_statement
  "continue"
  (label_expression)) @jump.labeled

; Comments
(comment) @comment
