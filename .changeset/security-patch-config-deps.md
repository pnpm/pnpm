---
"pnpm": minor
---

Added support for distributing security patches via `configDependencies` using static configuration in `pnpm-workspace.yaml`:

- Allowed `patchedDependencies` (and `allowUnusedPatches`) to be loaded from `configDependencies` via `include` with package-confined patch paths.
- Added `patchedDependencies.unused` (`error`, `warn`, or `ignore`) and per-patch `unused` policy overrides, matching `overrides` and `catalogs` semantics.
- Added `fixes` (list of GHSA advisory IDs) on detailed `patchedDependencies` entries so `pnpm audit` suppresses matching advisories when the patch is recorded in `pnpm-lock.yaml` and applied.
