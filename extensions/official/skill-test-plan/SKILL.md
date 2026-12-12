---
name: test-plan
description: Turn changed behavior into a focused matrix of verifiable test cases.
---

# Test Plan

1. Read the requested behavior and diff. List the observable contracts and classify failure impact.
2. Pick the cheapest test level that exercises each contract. Include a normal case, a boundary and a recovery case where meaningful.
3. Specify setup, action and an observable assertion per case. Identify which existing tests already cover them.
4. Return a prioritized matrix with exact commands and a short manual checklist for interactions automation cannot observe.
