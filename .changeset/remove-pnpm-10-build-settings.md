---
"pnpm": major
---

`onlyBuiltDependencies`, `onlyBuiltDependenciesFile`, `neverBuiltDependencies`, and `ignoredBuiltDependencies` are now reported as unrecognized settings, with `allowBuilds` named as their replacement. If the running pnpm satisfies the project's pin, `pnpm install` fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`.
