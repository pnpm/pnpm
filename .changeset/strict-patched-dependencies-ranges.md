---
"pnpm": patch
---

`patchedDependencies` keys now read their version range the way npm's `semver` does. pnpm rejects a key whose range npm rejects, such as `pkg@x.1.0` or `pkg@01.02.03`, with `ERR_PNPM_PATCH_NON_SEMVER_RANGE`. Ranges such as `pkg@1.2+build` are now accepted, and `pkg@1.2.3-alpha <1` no longer patches `0.0.0` [#18969](https://github.com/pnpm/pnpm/issues/18969).
