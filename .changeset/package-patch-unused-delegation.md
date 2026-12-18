---
"pnpm": patch
---

Delegating `patchedDependencies` to a config dependency in `include` now also lets it set `patchedDependencies.unused`. The policy applies only to that package's patches. Before, a config dependency such as `@pnpm/security-patches` failed with `ERR_PNPM_SETTING_NOT_DELEGATED` unless `patchedDependencies.unused` was listed too.

Delegating `overrides` or `permissions` to a local file now also lets it set the `unused` policy nested in that setting.
