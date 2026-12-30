---
"pnpm": patch
---

`pnpm deploy --frozen-lockfile` now deploys the lockfile changes made by the `preResolution` hook. The hook runs once, on the workspace lockfile. It no longer runs again on the lockfile generated in the deploy directory [#19368](https://github.com/pnpm/pnpm/pull/19368).
