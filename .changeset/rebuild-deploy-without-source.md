---
"pnpm": patch
---

`pnpm rebuild` now works in a `pnpm deploy` target that was copied away from its workspace. A workspace package that the deploy installed as a `file:` dependency is rebuilt from its deployed copy when its source directory no longer exists [#18951](https://github.com/pnpm/pnpm/issues/18951).
