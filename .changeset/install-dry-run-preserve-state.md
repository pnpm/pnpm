---
"pnpm": patch
---

`pnpm install --dry-run` no longer recreates a missing `pnpm-lock.yaml` or updates the workspace state in `node_modules` after a previous install.
