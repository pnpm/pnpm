---
"pnpm": patch
---

Reading and writing lockfiles under `lockfile.format: v13` uses less memory and CPU time when packages form deep peer chains or dependency cycles.
