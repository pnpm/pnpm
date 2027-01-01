---
"pnpm": patch
---

With `lockfile.integrityTarget: tar`, pnpm now caches the build output of a package it downloaded in the same install. Previously it could skip caching the output, and the next install built the package again [#19545](https://github.com/pnpm/pnpm/issues/19545).
