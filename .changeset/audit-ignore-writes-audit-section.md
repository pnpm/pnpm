---
"pnpm": patch
---

`pnpm audit --ignore` now creates an `audit.ignore` list in a `pnpm-workspace.yaml` that has no ignore list yet. A file that already has `auditConfig.ignoreGhsas` keeps using it.
