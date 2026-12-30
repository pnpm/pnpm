---
"pnpm": patch
---

Sped up `pnpm store prune`. Removing 41,244 files now takes 1.3 seconds on macOS, down from 2.2 seconds. On Linux it takes 0.14 seconds, down from 0.3 seconds.
