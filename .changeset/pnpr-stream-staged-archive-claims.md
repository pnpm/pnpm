---
"@pnpm/pnpr": patch
---

A publish that references a staged archive now streams the archive from storage. The registry no longer reads the whole archive into memory, so concurrent publishes of large staged archives no longer raise memory use by up to 100 MiB per archive [#19039](https://github.com/pnpm/pnpm/issues/19039).
