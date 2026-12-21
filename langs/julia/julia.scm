; Functions, macros & lambdas
(function_definition
  (signature
    (call_expression
      (identifier) @function.name))) @function

(function_definition
  (signature
    (typed_expression
      (call_expression
        (identifier) @function.name)))) @function

(function_definition
  (signature
    (where_expression
      (call_expression
        (identifier) @function.name)))) @function

(function_definition
  (signature
    (where_expression
      (typed_expression
        (call_expression
          (identifier) @function.name))))) @function

(function_definition
  (signature
    (call_expression
      (field_expression
        (identifier) @function.name .)))) @function

(assignment
  .
  [
    (call_expression
      (identifier) @function.name)
    (typed_expression
      .
      (call_expression
        (identifier) @function.name))
    (where_expression
      .
      (call_expression
        (identifier) @function.name))
    (where_expression
      .
      (typed_expression
        .
        (call_expression
          (identifier) @function.name)))
  ]) @function

(macro_definition
  (signature
    (call_expression
      (identifier) @function.name))) @function

(arrow_function_expression) @lambda
(do_clause) @lambda
(function_definition
  (signature
    (argument_list))) @lambda

; Conditionals
(if_statement) @branch.if
(elseif_clause) @branch.elif
(else_clause) @branch.else
(ternary_expression) @branch.ternary
(if_clause) @branch.if

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_statement) @loop
(while_statement) @loop
(for_clause) @loop

; Short-circuit logical operators
((binary_expression
  (operator) @_op) @logical.and
  (#eq? @_op "&&"))
((binary_expression
  (operator) @_op) @logical.or
  (#eq? @_op "||"))

; Exits
(return_statement) @exit
((call_expression
  (identifier) @_fn) @exit
  (#match? @_fn "^(throw|rethrow|error)$"))

; Labeled jumps
((macrocall_expression
  (macro_identifier
    (identifier) @_macro)) @jump.labeled
  (#eq? @_macro "goto"))

; Comments
(line_comment) @comment
(block_comment) @comment
