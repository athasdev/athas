---
name: async-review
description: Check asynchronous state transitions for races and stale results.
---

# Async Review

1. Map tasks, ownership, shared state and cancellation points. Mark each point where execution can yield or re-enter a callback.
2. Walk through two overlapping requests finishing out of order, cancellation during a write and closing the owner mid-request.
3. Check which result may commit and who releases resources on each path. Prefer an existing cancellation or generation mechanism.
4. Create a deterministic ordering test with controlled completions. Show how the final state and cleanup match the contract.
