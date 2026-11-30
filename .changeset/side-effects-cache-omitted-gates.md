---
"pnpm": patch
---

A `sideEffectsCache` object in `PNPM_CONFIG_SIDE_EFFECTS_CACHE` or in the result of an `updateConfig` hook that leaves out `read` or `write` now keeps the current value of that setting. Before, such an object turned a disabled side-effects cache back on.
