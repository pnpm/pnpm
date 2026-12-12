---
"pnpm": patch
---

`pnpm install --frozen-lockfile` now fails with `ERR_PNPM_OUTDATED_LOCKFILE` when `package.json` declares an optional dependency that `pnpm-lock.yaml` has no entry for. The error names the dependency. This includes an optional dependency that `pnpm install` could not resolve and left out of the lockfile, which has to be corrected or removed. A lockfile written with `supportedArchitectures.resolve` may still leave out optional dependencies [#18902](https://github.com/pnpm/pnpm/issues/18902).
