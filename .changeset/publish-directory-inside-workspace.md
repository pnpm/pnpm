---
"pnpm": patch
---

`pnpm pack` and `pnpm publish` accept a `publishConfig.directory` outside the package if it is inside the workspace, such as `../../dist/packages/foo` [#18578](https://github.com/pnpm/pnpm/issues/18578).
