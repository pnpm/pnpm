---
"@pnpm/workspace.state": patch
"pnpm": patch
---

Fixed `pnpm run` sometimes failing with "Unexpected end of JSON input" when several pnpm processes run in the same workspace at the same time.
