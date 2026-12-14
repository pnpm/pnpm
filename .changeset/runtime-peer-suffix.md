---
"pnpm": patch
---

With `dedupePeers` enabled, a package that takes a Node.js runtime as a peer now records it as `node@runtime:<version>` in the lockfile. It was recorded as `node@node@runtime:<version>`.
