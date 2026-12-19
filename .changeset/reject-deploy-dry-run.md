---
"pnpm": patch
---

`pnpm deploy --dry-run` now fails without touching the target directory. The flag was accepted and ignored, so deploy copied and installed the project instead of running as a dry run [#19252](https://github.com/pnpm/pnpm/issues/19252).
