---
"pnpm": patch
"@pnpm/pnpr": patch
---

`pnpm install` now also caches the release records of access-gated packages from registries declared `serverType: pnpr`, so later installs do not fetch them again. A cached record of a caller-gated package is reused only after the install has checked read access with the registry, and pnpr keeps the `immutable` marker on gated records so only finished records are kept. Each record stays in the cache namespace of the caller that fetched it [pnpm/tasks#244](https://github.com/pnpm/tasks/issues/244).
