---
"pnpm": minor
---

pnpm now warns when `pnpm-workspace.yaml` sets `hoist`, `hoistPattern`, `publicHoistPattern`, `shamefullyHoist`, or `hoistingLimits`. The settings still apply. The warning explains how to migrate each setting or when to remove it for your linker.
