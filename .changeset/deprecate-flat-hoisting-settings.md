---
"pnpm": minor
---

pnpm now warns when `pnpm-workspace.yaml` sets `hoist`, `hoistPattern`, `publicHoistPattern`, `shamefullyHoist`, or `hoistingLimits`. The settings still apply. The warning names the option of the `nodeLinker` object to use instead.
