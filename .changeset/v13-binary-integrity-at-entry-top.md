---
"pnpm": patch
---

With `lockfile.format: v13`, the `integrity` of a runtime's archive is now a field of the package entry, like a tarball's. A runtime with an archive per platform keeps the `integrity` of each one in its `resolution`.
