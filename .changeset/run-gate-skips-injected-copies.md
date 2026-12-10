---
"pnpm": patch
---

`verifyDepsBeforeRun` no longer requires a workspace dependency to be installed when the selected project holds an injected copy of it. This applies to a shared lockfile with `injectWorkspacePackages` on and `dedupeInjectedDeps` off.
