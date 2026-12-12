---
name: performance-profile
description: Measure a slow interaction and isolate the work that dominates it.
---

# Performance Profile

1. Define a repeatable workload and a user-visible metric. Capture hardware, build mode and dataset size.
2. Warm up separately and collect multiple baseline samples. Profile the slow path and distinguish CPU work, allocation, I/O and waiting.
3. Form a hypothesis tied to a stack or event. Change one cause and preserve observable behavior.
4. Repeat under the same conditions and report sample count, median and variability. Keep the simpler implementation when results overlap.
