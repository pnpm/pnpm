---
"pnpm": patch
---

`pnpm version from-git` now fails with `ERR_PNPM_INVALID_VERSION_FROM_GIT` on a tag that is not a valid version, as pnpm 11 did. A tag like `v1.2.0beta`, `v01.2.0` or `v1.2.0-01` was read loosely and wrote a version the tag doesn't hold, such as `1.2.0-beta`.
