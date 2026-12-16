---
"pnpm": patch
---

Messages that `readPackage` and `afterAllResolved` hooks write with `context.log()` are now reported when more than one pnpmfile is loaded, such as a global pnpmfile beside the project's. Each message names the pnpmfile that wrote it [#19003](https://github.com/pnpm/pnpm/issues/19003).
