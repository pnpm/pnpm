---
"pnpm": patch
---

A `patchedDependencies` key written with a leading `v`, such as `foo@v1.2.3`, now applies the patch to `foo@1.2.3`. An exact key now matches regardless of build metadata, so `foo@1.2.3+build` patches `foo@1.2.3`. Two keys for the same version, such as `foo@1.2.3` and `foo@v1.2.3`, now fail with `ERR_PNPM_PATCH_DUPLICATE_VERSION` [#18970](https://github.com/pnpm/pnpm/issues/18970).
