---
"pnpm": patch
---

`pnpm install --frozen-lockfile` now makes fewer registry requests when checking `minimumReleaseAge` after a dependency changes [#19406](https://github.com/orgs/pnpm/discussions/19406).
