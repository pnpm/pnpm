---
"pnpm": patch
---

`pnpm view` now strips control characters and invisible formatting characters from registry metadata before printing it. In the summary and when several fields are selected, line breaks and tabs inside a value become spaces. `--json` output is unchanged.
