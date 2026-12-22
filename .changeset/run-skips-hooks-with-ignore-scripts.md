---
"pnpm": patch
---

With `ignoreScripts: true`, `pnpm run <name>` and shortcuts such as `pnpm test` now skip the `pre<name>` and `post<name>` scripts, as npm does. The named script still runs [pnpm/pnpm.io#671](https://github.com/pnpm/pnpm.io/issues/671).
