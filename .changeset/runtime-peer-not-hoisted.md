---
"pnpm": patch
---

pnpm no longer hoists a runtime that a package takes as a peer dependency. A hoisted runtime put its `node` command on the `PATH` of the build scripts of every other dependency.
