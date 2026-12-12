---
name: database-migration
description: Plan an incremental schema change with validation and recovery steps.
---

# Database Migration

1. Inspect the current schema, migration conventions, data volume estimates and all writers and readers.
2. Separate additive schema work, compatible application changes, resumable backfill and eventual cleanup. Identify locks and transaction boundaries.
3. Specify checks for nulls, duplicates, record counts and consistency during mixed-version operation. Include pause and resume criteria.
4. Test on a disposable database with representative old rows. Report recovery options for each stage and flag any irreversible transformation before execution.
