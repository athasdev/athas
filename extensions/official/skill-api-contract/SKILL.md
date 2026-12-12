---
name: api-contract
description: Compare producer and consumer behavior for an API change.
---

# API Contract Review

1. Locate the schema, handler, generated clients and representative callers. Capture before and after request and response examples with synthetic data.
2. Check required fields, missing versus null, unknown enum values, pagination and error payloads.
3. Trace old clients against the new server and new clients against the old server. Identify the safe rollout order.
4. Add contract tests for incompatible edges when implementation is requested. Return a compatibility table and migration notes.
