---
"pnpm": patch
---

`pnpm dist-tag add` now fails with `ERR_PNPM_DIST_TAG_ADD_INVALID_VERSION` when the version is not strict semver, such as `1.0.0beta` or `01.0.0`. pnpm sent such a version to the registry as written [#18820](https://github.com/pnpm/pnpm/pull/18820).
