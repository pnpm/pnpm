---
"pnpm": major
---

pnpm no longer reads these deprecated settings: `auditConfig`, `auditLevel`, `catalogPrune`, `cleanupUnusedCatalogs`, `dedupePeerDependents`, `dedupePeers`, `enableGlobalVirtualStore`, `ignoredOptionalDependencies`, `namedRegistries`, `nodeExperimentalPackageMap`, `nodePackageMapType`, `peerDependencyRules`, `registrySupportsTimeField`, `sideEffectsCacheReadonly`, `updateConfig`, and `warnUnusedOverrides`. A `pnpm-workspace.yaml` that sets one gets the unrecognized-setting warning, which names the replacement. If the running pnpm satisfies the project's `packageManager` pin, the command fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. The `--node-experimental-package-map` and `--side-effects-cache-readonly` flags are removed too. The migration guide lists each replacement.

A lockfile resolved with `dedupePeers: true` or `dedupePeerDependents: true`, or one that records a non-empty `ignoredOptionalDependencies` list, is out of date. A frozen install fails on it until `pnpm install --no-frozen-lockfile` resolves it again.
