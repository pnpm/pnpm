---
"pnpm": major
---

Remove `lockfile.includeResolutionSettings` from `pnpm-workspace.yaml`. pnpm now rejects this setting. The lockfile always records `autoDedupe`, `dedupeInjectedDeps`, and `linkWorkspacePackages` [#19510](https://github.com/pnpm/pnpm/pull/19510).
