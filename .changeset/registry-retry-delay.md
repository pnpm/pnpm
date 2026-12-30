---
"pnpm": major
"@pnpm/pnpr": minor
---

Registry requests now wait 500 to 1000 ms before the first retry and 2 to 4 seconds before the second by default. For HTTP 429 and 503 responses, the wait respects `Retry-After` up to `fetchRetryMaxtimeout`.
