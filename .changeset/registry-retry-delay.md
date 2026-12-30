---
"pnpm": major
---

pnpm now waits 500 to 1000 ms before the first registry retry and 2 to 4 seconds before the second by default. On HTTP 429 and 503, pnpm honors `Retry-After` up to `fetchRetryMaxtimeout`.
