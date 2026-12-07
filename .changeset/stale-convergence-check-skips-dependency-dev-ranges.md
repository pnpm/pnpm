---
"pnpm": patch
---

The stale convergence override warning no longer counts the ranges that dependencies declare in their `devDependencies`. An old range there no longer hides a stale override [#18742](https://github.com/pnpm/pnpm/issues/18742).
