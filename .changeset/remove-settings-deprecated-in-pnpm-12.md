---
"pnpm": major
---

pnpm no longer reads these deprecated settings: `auditConfig`, `auditLevel`, `catalogPrune`, `cleanupUnusedCatalogs`, `enableGlobalVirtualStore`, `namedRegistries`, `nodeExperimentalPackageMap`, `nodePackageMapType`, `registrySupportsTimeField`, `sideEffectsCacheReadonly`, `updateConfig`, and `warnUnusedOverrides`. A `pnpm-workspace.yaml` that sets one gets the unrecognized-setting warning, which names the replacement. If the running pnpm satisfies the project's `packageManager` pin, the command fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. The `--node-experimental-package-map` and `--side-effects-cache-readonly` flags are removed too. The migration guide lists each replacement.
