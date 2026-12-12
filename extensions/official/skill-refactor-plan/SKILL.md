---
name: refactor-plan
description: Find duplicate ownership and plan a behavior-preserving refactor.
---

# Refactor Plan

1. Trace one representative call from entry point to storage and back. Identify every independent copy of the same rule or state.
2. Choose the owner that already has the required inputs and the fewest outward dependencies. Note intentional differences between callers.
3. Define small migration steps with a characterization test at each boundary. Include the deletion of obsolete paths in the plan.
4. Return a file-level sequence, expected simplifications and checks for saved data, public APIs and runtime behavior.
