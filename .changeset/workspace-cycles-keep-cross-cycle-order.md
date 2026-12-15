---
"pnpm": patch
---

Recursive commands no longer run a workspace project before a dependency of it when the two projects are in different dependency cycles. pnpm now ignores only the dependencies inside a cycle when it orders projects [#18954](https://github.com/pnpm/pnpm/issues/18954).
