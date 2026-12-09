---
"pnpm": patch
---

With `lockfile.format: v13`, the `integrity` of a runtime's archive is now a field of the package entry, like a tarball's. A runtime with an archive per platform records each archive's `integrity` in its variant, beside the archive's `resolution`.
