---
"pnpm": patch
---

Fixed `pnpm add` and `pnpm pack <spec>` crashing on a package whose registry metadata has an empty `integrity`. pnpm now checks the tarball against the `shasum` in the metadata when there is one.
