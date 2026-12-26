---
"pnpm": patch
---

`pnpm rebuild` no longer applies a patch again to a dependency that is already patched. Each rebuild could insert the lines of some patches once more [#19318](https://github.com/pnpm/pnpm/issues/19318).
