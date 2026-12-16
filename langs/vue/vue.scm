; Script blocks with explicit lang="..." (e.g., ts, typescript, tsx, js, jsx)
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

; Plain <script> and <script setup> blocks default to JavaScript
((script_element
  (raw_text) @injection.content)
  (#set! injection.language "javascript"))

; Comments
(comment) @comment
