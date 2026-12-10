---
"pnpm": patch
---

`pnpm install` now also upgrades a locked direct dependency when the raised peer requirement comes from a dependency of a new or changed dependency. pnpm already did this when the new or changed dependency declared the peer itself [#18680](https://github.com/pnpm/pnpm/issues/18680).
