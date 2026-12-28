---
"pnpm": patch
---

Fixed `pnpm install` changing the locked version of an auto-installed peer when another workspace project added or removed an unrelated dependency [#19382](https://github.com/pnpm/pnpm/issues/19382).
