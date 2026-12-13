---
"pnpm": patch
---

`pnpm audit --fix=update` no longer runs an update when no advisory is selected for fixing. Previously it could still rewrite dependency ranges in `package.json`.
