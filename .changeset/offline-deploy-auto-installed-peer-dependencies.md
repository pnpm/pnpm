---
"pnpm": patch
---

`pnpm deploy --offline` no longer fails with `ERR_PNPM_NO_OFFLINE_META` for the dependencies of an automatically installed peer, such as Vite installed through Vitest. pnpm now takes them from the lockfile [#19409](https://github.com/pnpm/pnpm/issues/19409).
