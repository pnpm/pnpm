---
"pnpm": patch
---

`pnpm install` now also caches the release records of access-gated packages from registries declared `serverType: pnpr`, so later installs do not fetch them again. Each record is kept in the cache namespace of the caller that fetched it, and read access is still checked against the registry on every install [pnpm/tasks#244](https://github.com/pnpm/tasks/issues/244).
