---
"pnpm": patch
---

`pnpm clean` and `pnpm ci` now remove `node_modules/.pnpm-task-run-state-v1`, where recursive runs store the progress that `--resume-from` reads.
