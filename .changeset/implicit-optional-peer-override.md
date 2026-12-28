---
"pnpm": patch
---

Fixed `pnpm install` ignoring version overrides for optional peers declared only in `peerDependenciesMeta` when the package was missing from the store [#19391](https://github.com/pnpm/pnpm/issues/19391).
