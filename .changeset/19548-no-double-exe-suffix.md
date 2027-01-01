---
"pnpm": patch
---

Fixed PowerShell (`.ps1`) and batch (`.cmd`) shims appending an extra `.exe` suffix when a script shebang already specifies an `.exe` interpreter such as `node.exe` [#19548](https://github.com/pnpm/pnpm/issues/19548).
