; Functions and methods
(function_declaration
  name: (identifier) @function.name
  body: (_)) @function

(method_declaration
  name: (field_identifier) @function.name
  body: (_)) @function

(func_literal) @lambda

; A function literal bound by a package-level `var` is a function named after the
; variable; one bound inside a function stays a lambda of that function. A spec that
; binds several names (`var a, b = ...`) can't pair each name with its value, so its
; function literals are reported as `<anonymous>`.
(source_file
  (var_declaration
    (var_spec
      value: (expression_list
        (func_literal) @function))))

(source_file
  (var_declaration
    (var_spec_list
      (var_spec
        value: (expression_list
          (func_literal) @function)))))

(source_file
  (var_declaration
    (var_spec
      .
      name: (identifier) @function.name
      .
      type: (_)?
      .
      value: (expression_list
        .
        (func_literal) @function .))))

(source_file
  (var_declaration
    (var_spec_list
      (var_spec
        .
        name: (identifier) @function.name
        .
        type: (_)?
        .
        value: (expression_list
          .
          (func_literal) @function .)))))

; Conditionals
(if_statement) @branch.if
(if_statement
  alternative: (if_statement) @branch.elif)
(if_statement
  alternative: (block) @branch.else)

; Switch and select
(expression_switch_statement) @branch.switch
(type_switch_statement) @branch.switch
(select_statement) @branch.switch
(expression_case) @branch.arm
(type_case) @branch.arm
(communication_case) @branch.arm
(default_case) @branch.arm.default

; Loops
(for_statement) @loop

; Logical operators
(binary_expression
  operator: "&&") @logical.and
(binary_expression
  operator: "||") @logical.or

; Exits and labeled jumps
(return_statement) @exit
; The `panic` built-in, only when unqualified (`pkg.panic` is not counted).
((call_expression
  function: (identifier) @_exit_fn) @exit
  (#eq? @_exit_fn "panic"))
(break_statement
  (label_name)) @jump.labeled
(continue_statement
  (label_name)) @jump.labeled
(goto_statement) @jump.labeled

; Comments
(comment) @comment
