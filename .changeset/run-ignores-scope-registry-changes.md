---
"pnpm": patch
---

`pnpm run` and `pnpm exec` no longer install dependencies first when only the registry of a scope has changed since the last install. The install ran when an `.npmrc` with a scoped registry was present for `pnpm install` and missing for later commands, as in a multi-stage Docker build [#19211](https://github.com/pnpm/pnpm/issues/19211).
