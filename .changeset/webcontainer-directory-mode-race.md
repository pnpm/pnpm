---
"pnpm": patch
---

On WebContainers and hosts without Linux's `/proc/self/fd`, pnpm fails a permission grant if a directory moves during the change. It attempts to restore the directory's original permissions [pnpm/tasks#63](https://github.com/pnpm/tasks/issues/63).
