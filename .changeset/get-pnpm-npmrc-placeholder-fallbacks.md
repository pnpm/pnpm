---
"get-pnpm": patch
---

`npx get-pnpm` now reads `${NAME-default}` and `${NAME:-default}` placeholders in npmrc files, and keeps a backslash-escaped placeholder literal, as pnpm does [#19261](https://github.com/pnpm/pnpm/issues/19261).
