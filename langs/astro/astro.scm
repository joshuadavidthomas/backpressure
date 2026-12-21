; Frontmatter TypeScript block (`--- ... ---`)
((frontmatter
  (frontmatter_js_block) @injection.content)
  (#set! injection.language "typescript"))

; Skip non-JS/TS data scripts (quoted or unquoted type; allowlist matches html.scm)
((script_element
  (start_tag
    (attribute
      (attribute_name) @_attr
      (quoted_attribute_value
        (attribute_value) @_type)))
  (raw_text) @injection.content)
  (#eq? @_attr "type")
  (#not-match? @_type "^(text/javascript|application/javascript|module|text/ecmascript|application/ecmascript)$")
  (#set! injection.language "none"))

((script_element
  (start_tag
    (attribute
      (attribute_name) @_attr
      (attribute_value) @_type))
  (raw_text) @injection.content)
  (#eq? @_attr "type")
  (#not-match? @_type "^(text/javascript|application/javascript|module|text/ecmascript|application/ecmascript)$")
  (#set! injection.language "none"))

; Explicit lang="..." or lang=... on <script>
((script_element
  (start_tag
    (attribute
      (attribute_name) @_attr
      (quoted_attribute_value
        (attribute_value) @injection.language)))
  (raw_text) @injection.content)
  (#eq? @_attr "lang"))

((script_element
  (start_tag
    (attribute
      (attribute_name) @_attr
      (attribute_value) @injection.language))
  (raw_text) @injection.content)
  (#eq? @_attr "lang"))

; Astro <script> blocks support TypeScript by default
((script_element
  (raw_text) @injection.content)
  (#set! injection.language "typescript"))

; Comments
(comment) @comment
