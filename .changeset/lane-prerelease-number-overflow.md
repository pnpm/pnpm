---
"pnpm": patch
---

`pnpm version` now fails with `ERR_PNPM_VERSIONING_PRERELEASE_OVERFLOW` when a package on a lane already has the largest prerelease number a version can hold. It no longer releases at a lower prerelease version [#18957](https://github.com/pnpm/pnpm/issues/18957).
