---
"pnpm": minor
---

You can now group fetch settings under `fetch`. Set `retry`, `timeout`, `warnTimeout`, and `minSpeed` together. Use `retry: 3` to set the number of retries, or a mapping with `count`, `factor`, `minTimeout`, and `maxTimeout`. Timeouts accept durations such as `500ms`, `10s`, or `1min`. The flat setting names still work.
