; Methods, constructors, destructors, operators, property accessors, local functions & lambdas
(method_declaration
  name: (identifier) @function.name
  body: (_)) @function

(constructor_declaration
  name: (identifier) @function.name
  body: (_)) @function

(destructor_declaration
  name: (identifier) @function.name
  body: (_)) @function

(operator_declaration
  operator: _ @function.name
  body: (_)) @function

; Conversion operators are named by their target type.
(conversion_operator_declaration
  type: (_) @function.name
  body: (_)) @function

(local_function_statement
  name: (identifier) @function.name
  body: (_)) @function

; Property and indexer accessors with a block or `=>` body, named after the
; property (`this` for indexers). Auto-properties and abstract or interface
; accessors (`get;`) have no body and are skipped.
(property_declaration
  name: (identifier) @function.name
  accessors: (accessor_list
    (accessor_declaration
      body: (_)) @function))

(property_declaration
  name: (identifier) @function.name
  value: (arrow_expression_clause)) @function

(indexer_declaration
  "this" @function.name
  accessors: (accessor_list
    (accessor_declaration
      body: (_)) @function))

(indexer_declaration
  "this" @function.name
  value: (arrow_expression_clause)) @function

(lambda_expression) @lambda
(anonymous_method_expression) @lambda

; Conditionals
(if_statement) @branch.if
(if_statement
  alternative: (if_statement) @branch.elif)
(if_statement
  alternative: (_) @branch.else)
(conditional_expression) @branch.ternary

; Switch statements & switch expressions
(switch_statement) @branch.switch
(switch_section
  "default") @branch.arm.default
(switch_section) @branch.arm

(switch_expression) @branch.switch
; `_ when cond =>` is a guarded arm, not the default.
((switch_expression_arm
  (discard)) @branch.arm.default
  (#not-match? @branch.arm.default "^_\\s+when\\b"))
(switch_expression_arm) @branch.arm

; Exception handling
(catch_clause) @branch.catch

; Loops
(for_statement) @loop
(foreach_statement) @loop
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
(throw_expression) @exit
(goto_statement) @jump.labeled

; Comments
(comment) @comment
(razor_comment) @comment
(html_comment) @comment
