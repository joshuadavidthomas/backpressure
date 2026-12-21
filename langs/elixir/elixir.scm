; Functions, macros & anonymous functions
((call
  target: (identifier) @_def_kw
  (arguments
    (call
      target: (identifier) @function.name))
  (do_block)) @function
  (#match? @_def_kw "^(def|defp|defmacro|defmacrop|defguard|defguardp)$"))

((call
  target: (identifier) @_def_kw
  (arguments
    (binary_operator
      left: (call
        target: (identifier) @function.name)
      operator: "when"))
  (do_block)) @function
  (#match? @_def_kw "^(def|defp|defmacro|defmacrop|defguard|defguardp)$"))

((call
  target: (identifier) @_def_kw
  (arguments
    (identifier) @function.name)
  (do_block)) @function
  (#match? @_def_kw "^(def|defp|defmacro|defmacrop|defguard|defguardp)$"))

((call
  target: (identifier) @_def_kw
  (arguments
    (call
      target: (identifier) @function.name)
    (keywords))) @function
  (#match? @_def_kw "^(def|defp|defmacro|defmacrop|defguard|defguardp)$"))

((call
  target: (identifier) @_def_kw
  (arguments
    (binary_operator
      left: (call
        target: (identifier) @function.name)
      operator: "when"))
  ) @function
  (#match? @_def_kw "^(def|defp|defmacro|defmacrop|defguard|defguardp)$"))

((call
  target: (identifier) @_def_kw
  (arguments
    (identifier) @function.name
    (keywords))) @function
  (#match? @_def_kw "^(def|defp|defmacro|defmacrop|defguard|defguardp)$"))

(anonymous_function) @lambda

; Conditionals
((call
  target: (identifier) @_if_kw
  (do_block)) @branch.if
  (#match? @_if_kw "^(if|unless|with)$"))

; Keyword forms (`if x, do: 1, else: 2`) capture `arguments` so the `else:` pair sits in a
; direct wrapper (`keywords`) of the branch, like `else_block` in a `do_block`.
((call
  target: (identifier) @_if_kw
  (arguments
    (keywords)) @branch.if)
  (#match? @_if_kw "^(if|unless|with)$"))

((call
  target: (identifier) @_if_kw
  (do_block
    (else_block) @branch.else))
  (#match? @_if_kw "^(if|unless|with)$"))

((call
  target: (identifier) @_if_kw
  (arguments
    (keywords
      (pair
        key: (keyword) @_else_key) @branch.else)))
  (#match? @_if_kw "^(if|unless|with)$")
  (#match? @_else_key "^else:"))

; `with` branches like an `if` on its first `<-` clause; each further `<-` clause is another
; decision, and its `else` clauses are alternatives summed into the `else` branch.
((call
  target: (identifier) @_with_kw
  (arguments
    (binary_operator
      operator: "<-")
    (binary_operator
      operator: "<-") @branch.arm))
  (#eq? @_with_kw "with"))

((call
  target: (identifier) @_with_kw
  (do_block
    (else_block
      (stab_clause) @branch.arm)))
  (#eq? @_with_kw "with"))

((call
  target: (identifier) @_with_kw
  (do_block
    (else_block
      (stab_clause
        left: (arguments
          (identifier) @_pat)) @branch.arm.default)))
  (#eq? @_with_kw "with")
  (#eq? @_pat "_"))

((call
  target: (identifier) @_with_kw
  (arguments
    (keywords
      (pair
        key: (keyword) @_else_key
        value: (block
          (stab_clause) @branch.arm)))))
  (#eq? @_with_kw "with")
  (#match? @_else_key "^else:"))

((call
  target: (identifier) @_with_kw
  (arguments
    (keywords
      (pair
        key: (keyword) @_else_key
        value: (block
          (stab_clause
            left: (arguments
              (identifier) @_pat)) @branch.arm.default)))))
  (#eq? @_with_kw "with")
  (#match? @_else_key "^else:")
  (#eq? @_pat "_"))

; Pattern matching & multi-way branches (case, cond, receive)
((call
  target: (identifier) @_sw_kw
  (do_block)) @branch.switch
  (#match? @_sw_kw "^(case|cond|receive)$"))

((call
  target: (identifier) @_sw_kw
  (do_block
    (stab_clause) @branch.arm))
  (#match? @_sw_kw "^(case|cond|receive)$"))

((call
  target: (identifier) @_sw_kw
  (do_block
    (stab_clause
      left: (arguments
        (identifier) @_pat)) @branch.arm.default))
  (#match? @_sw_kw "^(case|cond|receive)$")
  (#eq? @_pat "_"))

((call
  target: (identifier) @_sw_kw
  (do_block
    (stab_clause
      left: (arguments
        (boolean) @_pat)) @branch.arm.default))
  (#eq? @_sw_kw "cond")
  (#eq? @_pat "true"))

; Exception handling
(rescue_block) @branch.catch
(catch_block) @branch.catch

; Loops (comprehensions)
((call
  target: (identifier) @_loop_kw) @loop
  (#eq? @_loop_kw "for"))

; Short-circuit logical operators
(binary_operator
  operator: "and") @logical.and
(binary_operator
  operator: "&&") @logical.and
(binary_operator
  operator: "or") @logical.or
(binary_operator
  operator: "||") @logical.or

; Exits
((call
  target: (identifier) @_exit_kw) @exit
  (#match? @_exit_kw "^(raise|reraise|throw|exit)$"))

; Comments
(comment) @comment
