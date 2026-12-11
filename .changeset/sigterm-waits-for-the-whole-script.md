---
"pnpm": patch
---

When a signal such as `SIGTERM` reaches pnpm outside a terminal, as it does in a container, pnpm now waits for the script it runs to finish shutting down, however long that takes. The wait covers the processes the script started that stay in its process group. A container's grace period applies to the script again when pnpm runs as PID 1. A process that ignores the signal keeps pnpm waiting until a third signal or `SIGKILL` arrives [#18874](https://github.com/pnpm/pnpm/issues/18874).
