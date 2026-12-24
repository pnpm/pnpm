---
"pnpm": patch
---

`pnpm install` no longer hashes the uncompressed tar of a package whose `.tgz` the lockfile pins. After a project switches to `lockfile.integrityTarget: tar`, `pnpm install` may download packages again to learn their hashes, even if the store holds them.
