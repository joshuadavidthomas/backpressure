; Frontmatter TypeScript block (`--- ... ---`)
((frontmatter
  (frontmatter_js_block) @injection.content)
  (#set! injection.language "typescript"))

; Skip non-JS/TS data scripts
((script_element
  (start_tag
    (attribute
      (attribute_name) @_attr
      (quoted_attribute_value
        (attribute_value) @_type)))
  (raw_text) @injection.content)
  (#eq? @_attr "type")
  (#not-match? @_type "^(text/javascript|application/javascript|module)$")
  (#set! injection.language "none"))

; Explicit lang="..." on <script>
((script_element
  (start_tag
    (attribute
      (attribute_name) @_attr
      (quoted_attribute_value
        (attribute_value) @injection.language)))
  (raw_text) @injection.content)
  (#eq? @_attr "lang"))

; Astro <script> blocks support TypeScript by default
((script_element
  (raw_text) @injection.content)
  (#set! injection.language "typescript"))

; Comments
(comment) @comment
