---
"pnpm": patch
---

Fixed pinned pnpm installations failing or missing their cache when a project sets options such as `engineStrict`, `optional`, `ignoredOptionalDependencies`, `virtualStoreOnly`, `enableModulesDir`, `symlink`, or `sideEffectsCache.exclude`. Pinned pnpm installs now ignore unrelated project settings and reuse the cached installation across runs [pnpm/tasks#67](https://github.com/pnpm/tasks/issues/67).
