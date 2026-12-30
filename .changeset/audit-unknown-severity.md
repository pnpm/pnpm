---
"pnpm": patch
---

`pnpm audit` now reports an advisory whose severity is missing or unrecognized with the severity `unknown`, and exits with code 1 at every audit level. Previously, the advisory was left out of the report. Severity names from the registry are now matched in any letter case [#19383](https://github.com/pnpm/pnpm/issues/19383).
