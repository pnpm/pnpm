---
"pnpm": minor
---

When a sibling dependency raises its peer requirement, `pnpm install` can upgrade a locked direct dependency within the project's declared range. If satisfying the peer would require a downgrade, pnpm keeps the locked version and reports the unmet peer [#18680](https://github.com/pnpm/pnpm/issues/18680).
