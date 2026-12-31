---
"pnpm": minor
---

Set `audit.unused: warn` to have `pnpm audit` report unused entries in `audit.ignore`. Set it to `prune` to remove them during `pnpm audit --fix`. Filtered audits skip both warnings and pruning. The default is `ignore`. The deprecated `audit.ignorePrune` setting still works.
