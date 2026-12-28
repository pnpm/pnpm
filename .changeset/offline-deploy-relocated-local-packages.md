---
"pnpm": patch
---

`pnpm deploy` now keeps the locked dependencies of a `workspace:` or `file:` package when the deploy directory changes the relative path to that package. An offline deploy with a per-project lockfile or `--legacy` failed with `ERR_PNPM_NO_OFFLINE_META` in this case [#19408](https://github.com/pnpm/pnpm/issues/19408).
