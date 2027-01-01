---
"pnpm": minor
---

You can now group lockfile settings under `lockfile`. Set `dir`, `includeTarballUrl`, `excludeLinks`, `shared`, and `perBranch` in the `lockfile` section of `pnpm-workspace.yaml`. Use `perBranch: true` to set `gitBranchLockfile`, or a mapping with `enabled`, `merge`, and `mergeOn`. The existing `includeResolutionSettings`, `integrityTarget`, and `format` fields share the same section. The flat setting names still work [pnpm/tasks#351](https://github.com/pnpm/tasks/issues/351).
