---
"pnpm": patch
---

On Unix, a `SIGTERM` sent to the pnpm process now stops the script when `pnpm run` is a terminal's foreground job. pnpm passes the signal to the script and waits for it to exit. Previously the script kept running without a parent [#19198](https://github.com/pnpm/pnpm/issues/19198).
