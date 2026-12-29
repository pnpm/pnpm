---
"pnpm": patch
---

An install that follows a failed or interrupted install now removes the packages that the unfinished install linked into `node_modules` and the lockfile does not list. `pnpm install --force` removes such leftovers too [#19426](https://github.com/pnpm/pnpm/issues/19426).

The `afterAllResolved` hook now runs before pnpm links packages. When the hook throws, `node_modules` keeps its packages as they were.
