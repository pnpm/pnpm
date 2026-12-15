---
"pnpm": patch
"get-pnpm": patch
---

The download of the pnpm executable no longer sends `sec-fetch-*` request headers. Azure Artifacts answered such a request with a 400 when the executable's package was not yet cached from its upstream [#18949](https://github.com/pnpm/pnpm/issues/18949).
