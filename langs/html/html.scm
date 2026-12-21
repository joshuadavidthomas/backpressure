; Skip non-JavaScript data scripts (e.g. application/json, ld+json, importmap, templates)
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

; Explicit lang="..." or lang=... attribute (e.g. ts, typescript)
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

; Standard inline <script> blocks default to JavaScript
((script_element
  (raw_text) @injection.content)
  (#set! injection.language "javascript"))

; Comments
(comment) @comment
