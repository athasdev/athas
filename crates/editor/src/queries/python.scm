[
  "if"
  "elif"
  "else"
  "for"
  "while"
  "break"
  "continue"
  "return"
  "try"
  "except"
  "finally"
  "raise"
  "with"
  "import"
  "from"
  "yield"
  "await"
  "match"
  "case"
  "assert"
] @keyword.control

[(true) (false)] @constant.builtin.boolean
(none) @constant.builtin.null

(class_definition name: (identifier) @type)
((type (identifier) @type.builtin)
 (#match? @type.builtin "^(int|float|complex|str|bytes|bytearray|bool|list|tuple|dict|set|frozenset|object|type)$"))

(import_statement name: (dotted_name (identifier) @namespace))
(import_from_statement module_name: (dotted_name (identifier) @namespace))

(parameters (identifier) @variable.parameter)
(lambda_parameters (identifier) @variable.parameter)
(default_parameter name: (identifier) @variable.parameter)
(typed_parameter (identifier) @variable.parameter)
(typed_default_parameter name: (identifier) @variable.parameter)
(parameters (list_splat_pattern (identifier) @variable.parameter))
(parameters (dictionary_splat_pattern (identifier) @variable.parameter))

; After the parameters, so a method's `self` keeps this colour.
((identifier) @variable.builtin
 (#match? @variable.builtin "^(self|cls)$"))
