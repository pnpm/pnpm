---
"pnpm": patch
---

With the global virtual store, `pnpm install` no longer replaces the unchanged copy of an injected workspace package when the package has a build script that does not run, for example under `ignoreScripts: true`. Every install replaced the directory, which could break another process reading it [#19194](https://github.com/pnpm/pnpm/issues/19194).
