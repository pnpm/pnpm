---
"pnpm": minor
---

You can now group package trust settings under `trustPolicy`. Set `mode`, `ignoreAfter`, `exclude`, and `unused` together. The time window accepts durations such as `30d`. Use `unused: warn` to report unused exclusions or `unused: prune` to remove them. The scalar mode and flat settings still work.
