---
name: regression-test
description: Capture a reported bug in a deterministic test before fixing it.
---

# Regression Test

1. Reproduce the symptom using the smallest public entry point that still reaches the failure.
2. Build a fixture from the triggering inputs. Control time, randomness and external data using the repository’s test utilities.
3. Assert the user-visible contract. Run the test against the original behavior and verify the failure is for the intended reason.
4. Run it after the fix and with neighboring tests. Record the failing and passing evidence without reverting unrelated work.
