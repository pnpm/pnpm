---
"pnpm": patch
"@pnpm/pnpr": patch
---

`pnpm install` now caches the release records of access-gated packages from registries declared `serverType: pnpr`, so later installs do not fetch them again. pnpm reuses such a record only after the install has checked read access with the registry. Each record stays in the cache namespace of the caller that fetched it. pnpr now marks finished release records of access-gated packages `immutable` [pnpm/tasks#244](https://github.com/pnpm/tasks/issues/244).
