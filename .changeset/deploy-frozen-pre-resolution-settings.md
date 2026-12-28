---
"pnpm": patch
---

`pnpm deploy --frozen-lockfile` now runs the `preResolution` hook before it checks that the lockfile matches the current settings. Previously it failed with `ERR_PNPM_LOCKFILE_CONFIG_MISMATCH` even when the hook brought `pnpmfileChecksum` or another recorded setting up to date [#19415](https://github.com/pnpm/pnpm/issues/19415).
