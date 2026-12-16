---
"pnpm": patch
---

Sped up multi-entry updates to `pnpm-workspace.yaml` during `pnpm approve-builds`, `pnpm install`, `pnpm add --config`, and catalog migrations. Updating `allowBuilds`, `permissions`, `catalogs`, `configDependencies`, `overrides`, and `patchedDependencies` now scans and edits the manifest in one batch instead of once per entry [pnpm/tasks#334](https://github.com/pnpm/tasks/issues/334).
