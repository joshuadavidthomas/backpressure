; Functions, initializers, deinitializers, and property accessors
(function_declaration
  name: (simple_identifier) @function.name) @function

(init_declaration
  name: "init" @function.name
  body: (_)) @function

(deinit_declaration
  "deinit" @function.name
  body: (_)) @function

; Computed property getters and setters (explicit `get`/`set` or an implicit
; getter) and `willSet`/`didSet` observers, named after the property. Stored
; properties and protocol `{ get set }` requirements have no body.
(property_declaration
  name: (pattern
    bound_identifier: (simple_identifier) @function.name)
  computed_value: (computed_property
    [
      (computed_getter)
      (computed_setter)
      (computed_modify)
    ] @function))

(property_declaration
  name: (pattern
    bound_identifier: (simple_identifier) @function.name)
  computed_value: (computed_property
    (statements)) @function)

(property_declaration
  name: (pattern
    bound_identifier: (simple_identifier) @function.name)
  (willset_didset_block
    [
      (willset_clause)
      (didset_clause)
    ] @function))

; Subscripts are named `subscript`.
(subscript_declaration
  "subscript" @function.name
  (computed_property
    [
      (computed_getter)
      (computed_setter)
      (computed_modify)
    ] @function))

(subscript_declaration
  "subscript" @function.name
  (computed_property
    (statements)) @function)

(lambda_literal) @lambda

; A closure bound by a top-level or type-body stored property is a function named
; after the property; one bound inside a function stays a lambda of that function.
; Anchors pair each name with its own value in `let a = { ... }, b = { ... }`.
(source_file
  (property_declaration
    name: (pattern
      bound_identifier: (simple_identifier) @function.name)
    .
    (type_annotation)?
    .
    value: (lambda_literal) @function))

(class_body
  (property_declaration
    name: (pattern
      bound_identifier: (simple_identifier) @function.name)
    .
    (type_annotation)?
    .
    value: (lambda_literal) @function))

(enum_class_body
  (property_declaration
    name: (pattern
      bound_identifier: (simple_identifier) @function.name)
    .
    (type_annotation)?
    .
    value: (lambda_literal) @function))

; Conditionals
(if_statement) @branch.if
(if_statement
  (else)
  .
  (if_statement) @branch.elif)
(if_statement
  (else) @branch.else
  .
  (statements))
(guard_statement) @branch.if
(ternary_expression) @branch.ternary

; Switch
(switch_statement) @branch.switch
(switch_entry
  (default_keyword)) @branch.arm.default
(switch_entry) @branch.arm

; Loops
(for_statement) @loop
(while_statement) @loop
(repeat_while_statement) @loop

; Exception handling
(catch_block) @branch.catch

; Logical operators
(conjunction_expression) @logical.and
(disjunction_expression) @logical.or

; Exits & labeled jumps
((control_transfer_statement) @exit
  (#match? @exit "^(return|throw)\\b"))
; Never-returning standard library functions, only when unqualified (`Swift.fatalError`).
((call_expression
  .
  (simple_identifier) @_exit_fn) @exit
  (#match? @_exit_fn "^(fatalError|preconditionFailure)$"))
(control_transfer_statement
  ["break" "continue"]
  result: (_)) @jump.labeled

; Comments
(comment) @comment
(multiline_comment) @comment
