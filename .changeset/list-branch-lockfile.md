---
"pnpm": patch
---

Fixed `pnpm list --lockfile-only` omitting dependencies recorded only in the current branch's lockfile when `gitBranchLockfile` is enabled. `pnpm why` now also finds them when `node_modules` is absent [#19420](https://github.com/pnpm/pnpm/pull/19420).
