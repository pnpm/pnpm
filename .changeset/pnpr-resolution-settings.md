---
"@pnpm/pnpr": patch
---

pnpr now records `autoDedupe`, `dedupeInjectedDeps`, and `linkWorkspacePackages` in newly resolved pnpm lockfiles. Frozen requests can still use v9 lockfiles that omit these settings [#19510](https://github.com/pnpm/pnpm/pull/19510).
