; Functions, constructors, property accessors & lambdas
(function_declaration
  name: (identifier) @function.name
  (function_body)) @function

(secondary_constructor
  "constructor" @function.name
  (block)) @function

; Getters and setters with a block or `=` body, named after the property.
; Stored, abstract, and bodyless (`private set`) accessors are skipped.
(property_declaration
  (variable_declaration
    (identifier) @function.name)
  (getter
    (function_body)) @function)

(property_declaration
  (variable_declaration
    (identifier) @function.name)
  (setter
    (function_body)) @function)

(lambda_literal) @lambda
(anonymous_function) @lambda

; Conditionals
(if_expression) @branch.if
(if_expression
  "else"
  .
  (if_expression) @branch.elif)
(if_expression
  "else"
  .
  (_) @branch.else)

; When expressions
(when_expression) @branch.switch
(when_entry
  "else") @branch.arm.default
(when_entry) @branch.arm

; Exception handling
(catch_block) @branch.catch

; Loops
(for_statement) @loop
(while_statement) @loop
(do_while_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits & labeled jumps
(return_expression) @exit
(throw_expression) @exit
; Never-returning standard library functions, only when unqualified (`kotlin.error`).
((call_expression
  .
  (identifier) @_exit_fn) @exit
  (#match? @_exit_fn "^(error|TODO)$"))

; Labeled jumps: `break@outer` / `continue@outer`
((labeled_expression
  (label) @_label) @jump.labeled
  (#match? @_label "^(break|continue)@"))

; Comments
(line_comment) @comment
(block_comment) @comment
