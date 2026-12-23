---
"pnpm": patch
---

Fixed `pnpm run` sometimes staying open on Windows after one Ctrl+C when `cmd` was waiting at its "Terminate batch job (Y/N)?" prompt. pnpm could mistake an unrelated older process for a script that was still running.
