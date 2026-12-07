---
"pnpm": patch
---

The stale convergence override warning no longer counts the `devDependencies` of installed packages, which pnpm never installs. An old range there no longer hides a stale override [#18742](https://github.com/pnpm/pnpm/issues/18742).
