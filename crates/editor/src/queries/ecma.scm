; JavaScript and TypeScript alike, read after the grammars' own queries.

[
  "if"
  "else"
  "switch"
  "case"
  "default"
  "for"
  "while"
  "do"
  "break"
  "continue"
  "return"
  "throw"
  "try"
  "catch"
  "finally"
  "import"
  "export"
  "from"
  "await"
  "yield"
  "with"
] @keyword.control

(regex) @string.regex
(regex "/" @string.regex)
(escape_sequence) @string.escape
[(true) (false)] @constant.builtin.boolean
[(null) (undefined)] @constant.builtin.null

(new_expression constructor: (identifier) @constructor)
(namespace_import (identifier) @namespace)

; After the TypeScript query, whose capitalised-identifier pattern would draw these as types.
([
  (identifier)
  (shorthand_property_identifier)
  (shorthand_property_identifier_pattern)
 ] @constant
 (#match? @constant "^[A-Z_][A-Z\\d_]+$"))
