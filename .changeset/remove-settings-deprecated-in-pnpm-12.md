---
"pnpm": major
---

pnpm no longer reads these settings, which pnpm 12 deprecated: `auditConfig`, `auditLevel`, `cleanupUnusedCatalogs`, `enableGlobalVirtualStore`, `nodeExperimentalPackageMap`, `nodePackageMapType`, `registrySupportsTimeField`, `sideEffectsCacheReadonly`, and `updateConfig`. A `pnpm-workspace.yaml` that sets one gets the unrecognized-setting warning, which names the replacement. If the running pnpm satisfies the project's `packageManager` pin, the command fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. See the migration guide for each replacement.
