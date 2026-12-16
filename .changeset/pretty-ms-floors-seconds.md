---
"pnpm": patch
---

Durations in the output, such as "Done in 59.9s", no longer round up to an invalid "60s" or "59m 60s". Seconds are now floored to one decimal [#19004](https://github.com/pnpm/pnpm/issues/19004).
