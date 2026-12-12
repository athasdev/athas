---
name: observability
description: Make failures diagnosable with useful events and bounded metrics.
---

# Observability Review

1. Trace a representative request through its boundaries. Identify where an operator loses the ability to distinguish timeout, rejection and application failure.
2. Reuse project tracing conventions and correlate work with opaque request IDs. Avoid user content, credentials and unbounded metric labels.
3. Choose a small set of events and measurements that distinguish the failure modes. Define units, outcomes and expected volume.
4. Exercise success and failure paths locally. Show sanitized sample output and how to follow one request without duplicate logs.
