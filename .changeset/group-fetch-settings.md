---
"pnpm": minor
---

You can now group fetch settings under `fetch`. Set `retries`, `timeout`, and `warn` together. Use `retries: 3` to set the number of retries, or a mapping with `max`, `factor`, `minDelay`, and `maxDelay`. Timeouts and delays accept durations such as `500ms`, `10s`, or `1min`. Set `slowRequest` and `slowDownload` under `warn` to choose when pnpm warns about a slow request or download. `slowDownload` accepts speeds such as `50KiB/s` or `1MiB/s`. The flat setting names still work.
