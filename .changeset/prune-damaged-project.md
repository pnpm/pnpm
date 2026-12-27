---
"pnpm": patch
---

`pnpm store prune` no longer fails with `ERR_PNPM_STORE_DIR_PRUNE_READ_MARK_DIR` when a project's `node_modules` has lost its files but kept its symlinks [#19371](https://github.com/pnpm/pnpm/issues/19371).
