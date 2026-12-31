---
"pnpm": patch
---

Fixed `pnpm config get -g globalPackagesConfig.virtual-store-type` returning `undefined` after setting the same key with `pnpm config set`.
