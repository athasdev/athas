---
name: dependency-upgrade
description: Upgrade a dependency while isolating compatibility changes.
---

# Dependency Upgrade

1. Identify the owning manifest, workspace constraints, lockfile and all direct users. Establish a passing baseline or record existing failures.
2. Read the target release notes for breaking changes, runtime requirements and migrations. Choose the smallest version range that meets the request.
3. Use the project package manager and inspect transitive changes. Keep unrelated upgrades out of the diff.
4. Run affected builds and tests including optional features used in CI. Summarize required caller changes and rollback steps.
