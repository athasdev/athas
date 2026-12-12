---
name: git-conflicts
description: Reconcile conflicting changes while preserving intent on both sides.
---

# Merge Conflict Resolution

1. Inspect repository status and identify whether the operation is a merge, rebase or cherry-pick. Preserve unrelated local edits.
2. Read the common base and both revisions for each conflict. Trace renamed symbols and changed caller expectations before choosing a resolution.
3. Combine compatible behavior in source files. Regenerate derived files with the owning tool and surface genuinely incompatible product choices.
4. Check for conflict markers, inspect the resulting diff and run affected tests. Leave history-changing operations to the requested workflow.
