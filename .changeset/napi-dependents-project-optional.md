---
"@pnpm/napi": patch
---

`getDependents()` follows a project's own `optionalDependencies` only when `includeDependencies` is also set. It still follows the optional dependencies of packages when `includeOptionalDependencies` is set.
