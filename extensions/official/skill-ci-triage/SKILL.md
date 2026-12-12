---
name: ci-triage
description: Trace a failed pipeline to its first actionable error and reproduce it locally.
---

# CI Triage

1. Identify the failed job, commit, toolchain, runner and exact command. Separate cancellation and skipped jobs from failures.
2. Find the earliest causal diagnostic in the log. Compare the same job on a recent successful run for dependency or environment drift.
3. Reproduce with the locked dependencies and matching flags. Reduce to the smallest failing command without bypassing checks.
4. Verify a proposed repair with the narrow command and the original job command. Distinguish local evidence from remote CI status.
