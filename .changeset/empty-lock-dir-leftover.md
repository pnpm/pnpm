---
"pnpm": patch
---

`pnpm install` no longer waits up to 10 minutes for a lock that no process holds. This happened on Windows when pnpm could not remove its own lock directory at the end of an install, for example in a terminal started by an app installed from an MSIX package. pnpm now also prints a warning when it waits for another pnpm process that is replacing packages in the same `node_modules` [#19357](https://github.com/pnpm/pnpm/issues/19357).
