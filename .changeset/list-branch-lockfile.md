---
"pnpm": patch
---

Fixed `pnpm list --lockfile-only` omitting dependencies recorded only in the current branch's lockfile when `gitBranchLockfile` is enabled.
