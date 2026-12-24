---
"pnpm": patch
---

`pnpm clean` and `pnpm purge` now work in a project with installed dependencies in WebContainers. They failed with a "Directory not empty" error.
