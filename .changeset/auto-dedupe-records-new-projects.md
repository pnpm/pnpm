---
"pnpm": patch
---

`pnpm install` now adds a new workspace project that has no dependencies to `pnpm-lock.yaml` when `autoDedupe` or `pnprServer` is set.
