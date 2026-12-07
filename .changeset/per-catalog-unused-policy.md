---
"pnpm": major
---

Each catalog in `pnpm-workspace.yaml` now sets its own `unused` policy. A named catalog takes the same form as the default one, with its packages under `entries` and `unused: prune` next to them. `catalog.unused: prune` now prunes only the default catalog.

An `include` list no longer accepts the `catalog.unused`, `overrides.unused`, and `permissions.unused` selectors. Delegating a catalog, `overrides`, or `permissions` also delegates its `unused` policy.
