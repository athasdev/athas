(formal_parameters
  [
    (identifier) @variable.parameter
    (assignment_pattern left: (identifier) @variable.parameter)
    (rest_pattern (identifier) @variable.parameter)
    (array_pattern (identifier) @variable.parameter)
    (object_pattern
      [
        (pair_pattern value: (identifier) @variable.parameter)
        (shorthand_property_identifier_pattern) @variable.parameter
      ])
  ])
(arrow_function parameter: (identifier) @variable.parameter)
