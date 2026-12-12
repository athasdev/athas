---
name: end-to-end-tests
description: Build a repeatable test for a critical user journey using existing tooling.
---

# End-to-End Tests

1. Select one user goal and identify the visible success signal. Use an isolated test account or local fixture.
2. Use accessible names and roles for interactions. Wait for observable state transitions and keep setup independent of prior tests.
3. Exercise the primary path and a realistic recovery path. Assert persistence by reopening the view when relevant.
4. Run the test twice from a clean fixture. On failure retain the last observable step and a sanitized trace.
