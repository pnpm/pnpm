---
"pnpm": patch
---

`pnpm install` and `pnpm fetch` now bound the store-index write queue, reducing peak memory usage during large cold installs and store prefetches.
