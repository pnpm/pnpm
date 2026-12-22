---
"pnpm": patch
---

Fixed `pnpm deploy --offline` and `pnpm install --offline` failing with `ERR_PNPM_NO_OFFLINE_META` for a locked optional dependency that the current platform skips. pnpm now reads such a package from the lockfile when the store and the metadata cache do not have it [#19216](https://github.com/pnpm/pnpm/issues/19216).
