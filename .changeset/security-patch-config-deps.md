---
"pnpm": minor
---

Added support for distributing security patches via `configDependencies` using static configuration in `pnpm-workspace.yaml`:

- Allowed `patchedDependencies` to be loaded from `configDependencies` via `include` with package-confined patch paths. `allowUnusedPatches` can also be loaded from `configDependencies` via `include`.
- Added `patchedDependencies.unused` (`error`, `warn`, or `ignore`) and per-patch `unused` policy overrides.
- Added `fixes` (list of GHSA advisory IDs) on detailed `patchedDependencies` entries. `pnpm audit` suppresses matching advisories when `pnpm-lock.yaml` records the patch.
