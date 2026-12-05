---
"pnpm": minor
---

pnpm now warns about settings in `pnpm-workspace.yaml` that pnpm 13 will not read, and names what to use instead. The deprecated settings are `auditConfig`, `auditLevel`, `catalogPrune`, `cleanupUnusedCatalogs`, `dedupePeerDependents`, `dedupePeers`, `enableGlobalVirtualStore`, `ignoredOptionalDependencies`, `namedRegistries`, `nodeExperimentalPackageMap`, `nodePackageMapType`, `peerDependencyRules`, `registrySupportsTimeField`, `sideEffectsCacheReadonly`, `updateConfig`, and `warnUnusedOverrides`. They still work in pnpm 12.
