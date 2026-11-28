---
"pnpm": patch
---

`pnpm install` limits concurrent package store file writes based on available CPU parallelism [pnpm/tasks#15](https://github.com/pnpm/tasks/issues/15).
