---
"pnpm": minor
---

Added the `allowBuildsPrune` setting. When set to `true`, `pnpm install`, `pnpm add`, `pnpm update`, `pnpm remove`, and `pnpm dedupe` drop decided `allowBuilds` entries from `pnpm-workspace.yaml` whose package is no longer in the freshly written lockfile.
