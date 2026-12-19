---
"pnpm": patch
---

Fixed bin shims interpolating unvalidated on-disk shebang interpreters and arguments, so a package shebang cannot inject shell syntax into generated `.sh`, `.ps1`, or `.cmd` shims [#19247](https://github.com/pnpm/pnpm/issues/19247).
