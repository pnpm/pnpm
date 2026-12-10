---
"pnpm": patch
---

On Windows, `@pnpm/napi` calls no longer hang after a `Ctrl+C` that the Node.js process survives, such as one handled by a `SIGINT` listener. Writes of the lockfile and other files then finish or fail.
