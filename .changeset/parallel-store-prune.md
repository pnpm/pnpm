---
"pnpm": patch
---

`pnpm store prune` now removes files on 4 threads. Removing 41,244 files went from 2.2 to 1.3 seconds on macOS and from 0.3 to 0.14 seconds on Linux.
