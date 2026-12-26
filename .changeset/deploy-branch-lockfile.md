---
"pnpm": patch
---

Fixed `pnpm deploy` omitting dependencies recorded only in the current branch's lockfile when `gitBranchLockfile` is enabled.
