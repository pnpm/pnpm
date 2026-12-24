---
"pnpm": patch
---

Reduced the peak memory use of `pnpm install`. pnpm now returns freed memory to the operating system sooner, and it keeps less registry metadata in memory after verifying the lockfile [#19330](https://github.com/pnpm/pnpm/issues/19330).
