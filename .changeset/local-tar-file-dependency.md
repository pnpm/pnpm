---
"pnpm": patch
---

A `file:` dependency on an uncompressed `.tar` archive now installs. Resolving it failed with `Failed to decode gzip: Corrupt data` [#19235](https://github.com/pnpm/pnpm/issues/19235).
