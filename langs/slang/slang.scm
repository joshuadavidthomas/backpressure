; Functions, methods, constructors, destructors & operators that have a body
; (`= default` and `= delete` have none), returning by value, by reference, or
; through up to three levels of pointer
(function_definition
  declarator: [
    (function_declarator
      declarator: [
        (identifier) @function.name
        (field_identifier) @function.name
        (destructor_name) @function.name
        (operator_name) @function.name
        (qualified_identifier
          name: [(identifier) (destructor_name) (operator_name)] @function.name)
        (qualified_identifier
          name: (qualified_identifier
            name: [(identifier) (destructor_name) (operator_name)] @function.name))
      ])
    (reference_declarator
      (function_declarator
        declarator: [
          (identifier) @function.name
          (field_identifier) @function.name
          (destructor_name) @function.name
          (operator_name) @function.name
          (qualified_identifier
            name: [(identifier) (destructor_name) (operator_name)] @function.name)
          (qualified_identifier
            name: (qualified_identifier
              name: [(identifier) (destructor_name) (operator_name)] @function.name))
        ]))
    (pointer_declarator
      declarator: (function_declarator
        declarator: [
          (identifier) @function.name
          (field_identifier) @function.name
          (destructor_name) @function.name
          (operator_name) @function.name
          (qualified_identifier
            name: [(identifier) (destructor_name) (operator_name)] @function.name)
          (qualified_identifier
            name: (qualified_identifier
              name: [(identifier) (destructor_name) (operator_name)] @function.name))
        ]))
    (pointer_declarator
      declarator: (pointer_declarator
        declarator: (function_declarator
          declarator: [
            (identifier) @function.name
            (field_identifier) @function.name
            (destructor_name) @function.name
            (operator_name) @function.name
            (qualified_identifier
              name: [(identifier) (destructor_name) (operator_name)] @function.name)
            (qualified_identifier
              name: (qualified_identifier
                name: [(identifier) (destructor_name) (operator_name)] @function.name))
          ])))
    (pointer_declarator
      declarator: (pointer_declarator
        declarator: (pointer_declarator
          declarator: (function_declarator
            declarator: [
              (identifier) @function.name
              (field_identifier) @function.name
              (destructor_name) @function.name
              (operator_name) @function.name
              (qualified_identifier
                name: [(identifier) (destructor_name) (operator_name)] @function.name)
              (qualified_identifier
                name: (qualified_identifier
                  name: [(identifier) (destructor_name) (operator_name)] @function.name))
            ]))))
  ]
  body: (_)) @function

; Conversion operators are named by their target type.
(function_definition
  declarator: [
    (operator_cast
      type: (_) @function.name)
    (qualified_identifier
      name: (operator_cast
        type: (_) @function.name))
  ]
  body: (_)) @function

; Initializers

(init_declaration
  "__init" @function.name) @function

(lambda_expression) @lambda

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
(for_range_loop) @loop
(while_statement) @loop
(do_statement) @loop

; Short-circuit logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits
(return_statement) @exit
(throw_statement) @exit
(discard_statement) @exit

; Comments
(comment) @comment
