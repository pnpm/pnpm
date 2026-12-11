---
"pnpm": patch
---

After `SIGTERM`, pnpm now waits for the script it runs to finish shutting down, however long that takes. A container's grace period applies to the script again when pnpm runs as PID 1 [#18874](https://github.com/pnpm/pnpm/issues/18874).
