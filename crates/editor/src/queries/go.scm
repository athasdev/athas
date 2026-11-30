; The grammar's query ends with `(identifier) @variable` and `(field_identifier) @property`,
; which win over its own function patterns; these come after and win back.
(call_expression function: (identifier) @function)
((call_expression function: (identifier) @function.builtin)
 (#match? @function.builtin "^(append|cap|clear|close|complex|copy|delete|imag|len|make|max|min|new|panic|print|println|real|recover)$"))
(call_expression function: (selector_expression field: (field_identifier) @function.method))
(function_declaration name: (identifier) @function)
(method_declaration name: (field_identifier) @function.method)
(method_elem name: (field_identifier) @function.method)

(parameter_declaration name: (identifier) @variable.parameter)
(variadic_parameter_declaration name: (identifier) @variable.parameter)

(package_clause (package_identifier) @namespace)
(import_spec name: (package_identifier) @namespace)
(qualified_type package: (package_identifier) @namespace)

((type_identifier) @type.builtin
 (#match? @type.builtin "^(any|bool|byte|comparable|complex64|complex128|error|float32|float64|int|int8|int16|int32|int64|rune|string|uint|uint8|uint16|uint32|uint64|uintptr)$"))

(const_spec name: (identifier) @constant)
(label_name) @label

[
  "if"
  "else"
  "switch"
  "case"
  "default"
  "for"
  "range"
  "break"
  "continue"
  "return"
  "goto"
  "fallthrough"
  "select"
  "defer"
  "go"
  "import"
] @keyword.control

[(true) (false)] @constant.builtin.boolean
(nil) @constant.builtin.null
