---
"pnpm": patch
---

`pnpm deploy --offline` no longer fails with `ERR_PNPM_NO_OFFLINE_META` when the lockfile binds an optional peer to a package from elsewhere in the dependency graph. pnpm now reads that peer from the store, as it does for the rest of the locked graph [#18832](https://github.com/pnpm/pnpm/issues/18832).
