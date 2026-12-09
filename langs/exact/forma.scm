; Exact Forma (.forma) complexity query for backpressure (bp)

; Top-level declarative blocks
(component_block
  name: (identifier) @function.name) @function

(theme_block
  "theme" @function.name) @function

(icons_block
  "icons" @function.name) @function

(params_block
  "params" @function.name) @function

(dials_block
  "dials" @function.name) @function

(axes_block
  "axes" @function.name) @function

; Conditional token / param overrides
(when_clause) @branch.if

; Comments
(comment) @comment
