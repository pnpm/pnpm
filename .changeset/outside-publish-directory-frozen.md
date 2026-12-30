---
"pnpm": patch
---

`pnpm install --frozen-lockfile` now accepts the lockfile that `pnpm install` writes when a workspace project sets `publishConfig.directory` to a directory outside the project, such as `../../dist/lib`. It used to fail with `ERR_PNPM_OUTDATED_LOCKFILE` when the `package.json` in that directory differed from the one in the project.
