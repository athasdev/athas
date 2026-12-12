---
name: query-performance
description: Use query plans to diagnose slow database reads.
---

# Query Performance

1. Collect the actual query shape, representative parameters, schema and indexes. Keep private values out of the report.
2. Inspect a read-only plan in a safe environment. Compare estimated cardinality, scan types, join order, sorting and repeated queries.
3. Change one factor at a time. Account for index size and write costs and verify pagination, ordering and null semantics.
4. Compare equivalent datasets and cache conditions. Return measured timing, plan differences and the smallest justified change.
