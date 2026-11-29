---
"pnpm": patch
---

When more than two package archives are being extracted concurrently, `pnpm install` processes each archive's files sequentially. It keeps parallel extraction within one or two active archives [pnpm/tasks#15](https://github.com/pnpm/tasks/issues/15).
