---
"pnpm": patch
---

With `dedupePeers` enabled, the lockfile no longer repeats the package name when it records a Node.js runtime or a git dependency as a peer. A runtime is recorded as `node@runtime:<version>`. It was recorded as `node@node@runtime:<version>`. A git dependency reused from the lockfile is now recorded the same way as a freshly resolved one.
