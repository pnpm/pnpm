---
"@pnpm/pnpr": patch
---

pnpr uses less CPU when it serves cached tarballs and OCI layers from disk. It no longer zero-fills a new 64 KiB buffer for every chunk it reads [#19058](https://github.com/pnpm/pnpm/issues/19058).
