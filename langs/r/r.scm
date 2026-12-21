; Named function assignments (including shorthand lambdas \(x) ...)
(binary_operator
  lhs: (identifier) @function.name
  operator: "<-"
  rhs: (function_definition) @function)
(binary_operator
  lhs: (identifier) @function.name
  operator: "="
  rhs: (function_definition) @function)
(binary_operator
  lhs: (identifier) @function.name
  operator: "<<-"
  rhs: (function_definition) @function)

; Anonymous functions and shorthand lambdas
(function_definition) @lambda

; Conditionals
(if_statement) @branch.if
(if_statement
  alternative: (if_statement) @branch.elif)
(if_statement
  alternative: (_) @branch.else)

; Loops
(for_statement) @loop
(while_statement) @loop
(repeat_statement) @loop

; Scalar short-circuit logical operators (elementwise & / | are excluded)
(binary_operator
  operator: "&&") @logical.and
(binary_operator
  operator: "||") @logical.or

; Exits
((call
  function: (identifier) @_fn) @exit
  (#match? @_fn "^(return|stop)$"))

; Comments
(comment) @comment
