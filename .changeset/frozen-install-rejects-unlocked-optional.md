---
"pnpm": patch
---

`pnpm install` now fails when it cannot resolve an optional dependency that a project or a local directory dependency declares. It used to leave the dependency out and report it with an info line. An optional dependency of a package from a registry is still left out when it cannot be resolved.

`pnpm install --frozen-lockfile` now fails with `ERR_PNPM_OUTDATED_LOCKFILE` when `package.json` declares an optional dependency that `pnpm-lock.yaml` has no entry for. A lockfile written with `supportedArchitectures.resolve` may still leave out optional dependencies [#18902](https://github.com/pnpm/pnpm/issues/18902).
