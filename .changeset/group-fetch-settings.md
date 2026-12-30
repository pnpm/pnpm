---
"pnpm": minor
---

You can now group fetch settings under `fetch`. Set `retries`, `timeout`, `warnTimeout`, and `minSpeed` together. Use `retries: 3` to set the number of retries, or a mapping with `max`, `factor`, `minDelay`, and `maxDelay`. Timeouts and delays accept durations such as `500ms`, `10s`, or `1min`. The flat setting names still work.
