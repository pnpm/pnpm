---
"pnpm": patch
---

`pnpm audit --fix=update` now checks the lockfile of the current Git branch after updating when `gitBranchLockfile` is enabled. It used to check `pnpm-lock.yaml`, so it failed when that file was missing or reported fixed vulnerabilities as remaining [#19549](https://github.com/pnpm/pnpm/issues/19549).
