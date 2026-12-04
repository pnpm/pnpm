---
"pnpm": major
"@pnpm/pnpr": minor
---

pnpm now writes `pnpm-lock.yaml` in the `v13` format by default. pnpm reads and converts existing `v9` lockfiles to `v13` during installs. Configuring `lockfile.format: v9` now fails.

pnpr now accepts `dedupePeerDependents` and `linkWorkspacePackages` on resolve requests. Installs with `pnprServer` work with the `v13` lockfile format.
