; Methods & lambdas
(method
  name: (_) @function.name) @function

(singleton_method
  name: (_) @function.name) @function

(lambda) @lambda
(block) @lambda
(do_block) @lambda

; Conditionals
(if) @branch.if
(if_modifier) @branch.if
(unless) @branch.if
(unless_modifier) @branch.if
(elsif) @branch.elif
(else) @branch.else
(conditional) @branch.ternary

; Case / match
(case) @branch.switch
(when) @branch.arm

; Exception handling
(rescue) @branch.catch

; Loops
(for) @loop
(while) @loop
(while_modifier) @loop
(until) @loop
(until_modifier) @loop

; Short-circuit logical operators
(binary
  operator: "&&") @logical.and
(binary
  operator: "and") @logical.and
(binary
  operator: "||") @logical.or
(binary
  operator: "or") @logical.or

; Exits
(return) @exit

; Comments
(comment) @comment
