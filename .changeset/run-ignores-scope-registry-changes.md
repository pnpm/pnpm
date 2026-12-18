---
"@pnpm/exec.commands": patch
"pnpm": patch
---

`pnpm run` and `pnpm exec` no longer start an install when a scoped registry differs from the one the last install used, for example when the `.npmrc` that routes the scope is missing. The next `pnpm install` still resolves the affected packages against the current registry [#19211](https://github.com/pnpm/pnpm/issues/19211).
