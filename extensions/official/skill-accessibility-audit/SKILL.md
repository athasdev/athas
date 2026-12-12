---
name: accessibility-audit
description: Check focus order, screen reader names and keyboard access in a complete user flow.
---

# Accessibility Audit

1. Map the primary task from entry to completion, including cancellation and validation errors.
2. Traverse it using only the keyboard. Record missing focus indicators, traps, unreachable controls and where focus returns after dismissal.
3. Inspect the accessibility tree for duplicate IDs, missing names, roles and state changes. Check zoom, contrast and reduced motion where supported.
4. Report each blocker with its control, reproduction and expected behavior. Retest fixes with the same input and distinguish tree inspection from screen reader testing.
