---
name: pr-description
description: Draft a reviewable pull request from the actual branch diff.
---

# Pull Request Description

1. Determine the base and merge base. Inspect committed and local changes separately so the draft reflects the intended patch.
2. Explain the user problem and the implementation decision. Highlight risky paths, migrations and behavior that stayed compatible.
3. List checks with their actual outcomes and identify untested cases. Include visual evidence only when safe and authorized.
4. Use the repository template and return a suggested title and body. Do not submit the draft unless requested.
