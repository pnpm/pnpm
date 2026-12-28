---
"pnpm": patch
---

Fixed `pnpm add bar@catalog:custom` writing an invalid default catalog entry when `catalogMode` is `prefer` or `strict` [#19388](https://github.com/pnpm/pnpm/issues/19388).
