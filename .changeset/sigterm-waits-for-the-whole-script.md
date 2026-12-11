---
"pnpm": patch
---

After a signal such as `SIGTERM`, pnpm now waits for the script it runs, and for the processes the script started, to finish shutting down, however long that takes. A container's grace period applies to the script again when pnpm runs as PID 1. A process that ignores the signal keeps pnpm waiting until a third signal or `SIGKILL` arrives [#18874](https://github.com/pnpm/pnpm/issues/18874).
