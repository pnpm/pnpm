---
"pnpm": patch
---

When a new or changed dependency requires a newer version of a peer that the project depends on directly, `pnpm install` now upgrades that locked direct dependency within the project's declared range. If satisfying the peer would require a downgrade, pnpm keeps the locked version and reports the unmet peer [#18680](https://github.com/pnpm/pnpm/issues/18680).
