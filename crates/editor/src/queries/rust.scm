; Read after the grammar's own query: for the same node a later pattern wins.

[(integer_literal) (float_literal)] @number
(boolean_literal) @constant.builtin.boolean

; The grammar's constant pattern never matches: its regex ends in a stray quote.
((identifier) @constant
 (#match? @constant "^[A-Z][A-Z\\d_]+$"))
(const_item name: (identifier) @constant)
(static_item name: (identifier) @constant)

[
  "if"
  "else"
  "match"
  "loop"
  "while"
  "for"
  "in"
  "return"
  "break"
  "continue"
  "await"
  "yield"
] @keyword.control

(mod_item name: (identifier) @namespace)
(use_declaration argument: (identifier) @namespace)
(scoped_use_list path: (identifier) @namespace)
((scoped_identifier path: (identifier) @namespace)
 (#match? @namespace "^[a-z_]"))
((scoped_identifier path: (scoped_identifier name: (identifier) @namespace))
 (#match? @namespace "^[a-z_]"))
((scoped_type_identifier path: (identifier) @namespace)
 (#match? @namespace "^[a-z_]"))
((scoped_type_identifier path: (scoped_identifier name: (identifier) @namespace))
 (#match? @namespace "^[a-z_]"))

(closure_parameters (identifier) @variable.parameter)
(parameter pattern: (tuple_pattern (identifier) @variable.parameter))
(parameter pattern: (ref_pattern (identifier) @variable.parameter))
(self_parameter (self) @variable.builtin)

(macro_definition name: (identifier) @function.macro)
(macro_invocation
  macro: (scoped_identifier name: (identifier) @function.macro)
  "!" @function.macro)

(lifetime "'" @label)
