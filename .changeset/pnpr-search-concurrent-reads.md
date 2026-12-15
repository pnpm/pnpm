---
"@pnpm/pnpr": patch
---

Hosted package search on pnpr answers faster in large registries. A `maintainer:` search and the page of results now read several package documents in parallel, and a name search only sorts the names that match [#19046](https://github.com/pnpm/pnpm/issues/19046).
