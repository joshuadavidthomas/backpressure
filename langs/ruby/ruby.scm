; Methods & lambdas
(method
  name: (_) @function.name) @function

(singleton_method
  name: (_) @function.name) @function

; `-> { }` and `-> do end` wrap their body in a `block`/`do_block`; capture only the
; `lambda` so the closure nests once. Other blocks belong to a method call or index.
(lambda) @lambda
(call
  block: [
    (block)
    (do_block)
  ] @lambda)
(element_reference
  block: [
    (block)
    (do_block)
  ] @lambda)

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
(case
  (else) @branch.arm.default)

(case_match) @branch.switch
(in_clause) @branch.arm
(case_match
  else: (else) @branch.arm.default)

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
