---
name: design-system-audit
description: Unify repeated controls and styles using the project’s shared design system.
---

# Design System Audit

1. Find the shared component catalog, tokens and two representative uses of the control.
2. Compare dimensions, spacing, keyboard behavior, focus rings and disabled states. Separate accidental differences from intentional variants.
3. Replace local copies with the shared component. Extend its API only when the missing behavior has a clear purpose across callers.
4. Compare light and dark states before and after. List remaining exceptions and the caller that requires each.
