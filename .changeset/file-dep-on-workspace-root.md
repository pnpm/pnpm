---
"pnpm": patch
---

`pnpm install` now works when a workspace project depends on the workspace root through a path such as `file:..`. It failed with ``Empty path after `file:` scheme``, even with an existing lockfile that already recorded the dependency [#19527](https://github.com/pnpm/pnpm/issues/19527).
