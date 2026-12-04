---
"pnpm": patch
---

In a WebContainer, pnpm copies a parent directory's group permissions to the directories it creates. If one of those directories is replaced during that step, pnpm now reverts the change and fails [pnpm/tasks#63](https://github.com/pnpm/tasks/issues/63).
