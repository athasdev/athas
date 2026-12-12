---
name: flaky-tests
description: Isolate intermittent test failures caused by timing, order or shared resources.
---

# Flaky Tests

1. Preserve the first failing log, test seed, worker count and environment. Establish a bounded repeat count.
2. Compare isolated and suite runs, then vary one factor at a time such as test order, clock or parallelism.
3. Look for unfinished tasks, reused paths, shared ports and waits tied to elapsed time. Replace arbitrary sleeps with an observable condition and a timeout.
4. Repeat the original schedule and report attempts and failures. Keep residual uncertainty explicit even after clean runs.
