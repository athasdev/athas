(required_parameter pattern: (rest_pattern (identifier) @variable.parameter))
(required_parameter pattern: (array_pattern (identifier) @variable.parameter))
(required_parameter
  pattern: (object_pattern
    [
      (pair_pattern value: (identifier) @variable.parameter)
      (shorthand_property_identifier_pattern) @variable.parameter
    ]))
(arrow_function parameter: (identifier) @variable.parameter)
(internal_module name: (identifier) @namespace)
(enum_body name: (property_identifier) @constant)
