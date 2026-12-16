; Script blocks with explicit lang="..." (e.g., ts, typescript, js, javascript)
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

; Plain <script> blocks default to JavaScript
((script_element
  (raw_text) @injection.content)
  (#set! injection.language "javascript"))

; Comments
(comment) @comment
