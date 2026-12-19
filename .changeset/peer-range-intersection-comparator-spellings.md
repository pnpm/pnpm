---
"pnpm": patch
---

Peer dependency diagnostics now read comparators such as `=1.2.3` and `>= 1.2.3` correctly when intersecting the ranges of a missing peer. pnpm reported such ranges as conflicts or narrowed them to a single version [#19245](https://github.com/pnpm/pnpm/issues/19245).
