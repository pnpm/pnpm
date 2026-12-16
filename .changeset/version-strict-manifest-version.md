---
"pnpm": patch
---

`pnpm version` now fails with `ERR_PNPM_INVALID_VERSION` when the `version` field in `package.json` is not a valid version. A version like `1.2.0beta`, `01.2.0` or `1.2.0-01` was read loosely and bumped to a version it doesn't hold, such as `1.2.0`.
