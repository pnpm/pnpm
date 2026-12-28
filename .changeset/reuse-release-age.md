---
"pnpm": patch
---

`pnpm install --frozen-lockfile` now makes fewer registry requests when checking `minimumReleaseAge` after a dependency changes.
