---
name: responsive-layout
description: Find layout failures at narrow widths, high zoom and long translations.
---

# Responsive Layout

1. Identify the smallest supported container and measure available space after sidebars, padding and fixed controls.
2. Check just above and below each breakpoint using long labels, empty content and dense lists. Trace overflow to the first element whose minimum width exceeds its parent.
3. Use the existing layout primitives. Choose wrapping for actions, prioritization for metadata and scrolling only for intrinsically wide content.
4. Verify that controls stay reachable and focus remains visible while resizing. Record the widths and states checked.
