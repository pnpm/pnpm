---
"pnpm": patch
---

Removing a setting, catalog entry, or override from `pnpm-workspace.yaml` no longer changes the value of a multi-line setting written above it. Removing the last catalog entry or override no longer leaves the file ending in a blank line.
