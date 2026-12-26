---
"@pnpm/pnpr": minor
---

`pnpr` now serves cached upstream tarballs immediately when the cached metadata has expired, and revalidates that metadata in the background. Cache misses and archives older than `storage.cache.maxAge`, which defaults to 30 days, still wait for a metadata refresh [pnpm/pnpm discussion 18652](https://github.com/orgs/pnpm/discussions/18652).
