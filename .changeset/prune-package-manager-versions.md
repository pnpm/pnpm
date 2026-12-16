---
"pnpm": patch
---

`pnpm store prune` now removes the pnpm versions and other package managers that projects pinned but no pnpm ran since the previous prune. They are downloaded again the next time a project uses them [#19173](https://github.com/pnpm/pnpm/issues/19173).
