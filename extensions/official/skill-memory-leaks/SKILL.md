---
name: memory-leaks
description: Find retained resources across repeated open and close cycles.
---

# Memory Leak Investigation

1. Choose a bounded lifecycle such as opening and dismissing a document. Measure baseline memory and live object counts after warm-up.
2. Repeat equal batches and allow deferred cleanup to finish. Distinguish bounded cache growth from steady retention.
3. Compare heap snapshots or allocation traces. Follow references to owners, subscriptions, timers and pending tasks.
4. Fix the lifetime boundary and repeat the same cycles. Report retained counts and remaining caches with their limits.
