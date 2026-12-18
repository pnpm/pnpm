---
"pnpm": patch
---

Delegating `overrides`, `permissions`, or `patchedDependencies` in `include` now also lets the source set the `unused` policy nested in that setting. For `patchedDependencies`, this applies to config dependencies, whose policy covers only their own patches. Before, a config dependency such as `@pnpm/security-patches` failed with `ERR_PNPM_SETTING_NOT_DELEGATED` unless `patchedDependencies.unused` was listed too.
