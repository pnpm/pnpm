---
"pnpm": patch
---

`pnpm store status` now applies the `updateConfig` hooks of the pnpmfile, so it checks the global virtual store slots that `pnpm install` created when a hook changes `sideEffectsCache.exclude`.
