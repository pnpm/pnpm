---
"pnpm": patch
---

`pnpm fetch` no longer fails when the lockfile has an injected workspace package or a local directory dependency whose source is not present. It skips these packages and still fetches their dependencies.
