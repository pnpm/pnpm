---
"pnpm": patch
---

Fixed the PowerShell and Command Prompt shims of a package bin whose shebang names an `.exe` interpreter, such as `#!/usr/bin/env node.exe`. They looked for `node.exe.exe`, so the command failed in PowerShell [#19548](https://github.com/pnpm/pnpm/issues/19548).
