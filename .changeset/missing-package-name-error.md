---
"pnpm": patch
---

`pnpm install` now reports `ERR_PNPM_MISSING_PACKAGE_NAME` when a `file:` directory, a git repository, or a tarball URL that a project depends on has a `package.json` without a `name`. The install failed before with an internal error about a dependency path that "keys no lockfile entry". A workspace project without a `name` now fails the same way when another project injects it or depends on it through `file:`. pnpm linked such a project under `dedupeInjectedDeps`, which is on by default.
