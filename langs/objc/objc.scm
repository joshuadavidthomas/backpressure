; Functions, methods & blocks
(function_definition
  declarator: [
    (function_declarator
      declarator: (identifier) @function.name)
    (pointer_declarator
      declarator: (function_declarator
        declarator: (identifier) @function.name))
    (pointer_declarator
      declarator: (pointer_declarator
        declarator: (function_declarator
          declarator: (identifier) @function.name)))
    (pointer_declarator
      declarator: (pointer_declarator
        declarator: (pointer_declarator
          declarator: (function_declarator
            declarator: (identifier) @function.name))))
    (function_declarator
      declarator: (parenthesized_declarator
        (pointer_declarator
          declarator: (function_declarator
            declarator: (identifier) @function.name))))
  ]) @function

(method_definition
  (identifier) @function.name) @function

(method_definition
  (keyword_declarator
    .
    (identifier) @function.name)) @function

(method_definition) @function

(block_literal) @lambda

; Conditionals
(if_statement) @branch.if
(else_clause
  (if_statement) @branch.elif)
(else_clause) @branch.else
(conditional_expression) @branch.ternary

; Switch
(switch_statement) @branch.switch
(case_statement
  value: (_)) @branch.arm
(case_statement
  "default") @branch.arm.default

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_statement) @loop
(while_statement) @loop
(do_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits & jumps
(return_statement) @exit
(throw_statement) @exit
(goto_statement) @jump.labeled

; Comments
(comment) @comment
