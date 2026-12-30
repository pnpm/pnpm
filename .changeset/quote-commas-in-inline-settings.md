---
"pnpm": patch
---

pnpm now quotes a name or value that contains a comma or a bracket when it adds it to a setting written inline in `pnpm-workspace.yaml`, such as `catalog: {}`. Previously, the entry was split at the comma or bracket.
