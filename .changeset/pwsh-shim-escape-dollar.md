---
"pnpm": patch
---

PowerShell command shims now keep `$`, backticks, and double quotes in a bin path, an interpreter path, or a `NODE_PATH` entry as literal text [#18999](https://github.com/pnpm/pnpm/issues/18999).
