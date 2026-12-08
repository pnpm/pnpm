---
"pnpm": patch
---

Fixed pnpm crashing on an empty `integrity`. `pnpm install` now fails with an error when a lockfile entry for a binary or a runtime has an empty `integrity`. pnpm also reports an error for a config dependency whose inline integrity is empty, and for a custom fetcher's binary resolution with an empty `integrity`. `pnpm audit signatures` now reports a package whose registry metadata has an empty `integrity` as invalid.
