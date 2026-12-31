---
"@pnpm/pnpr": minor
---

pnpr now waits 500 to 1000 ms before the first retry of a Cargo or PyPI index request and 2 to 4 seconds before the second. On HTTP 429 and 503, pnpr honors `Retry-After` up to 60 seconds.
