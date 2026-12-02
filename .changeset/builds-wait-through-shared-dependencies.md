---
"@pnpm/building.during-install": patch
"pnpm": patch
---

Build scripts now wait for dependency builds reached through shared dependencies and dependency cycles [pnpm/tasks#325](https://github.com/pnpm/tasks/issues/325).
