---
"pnpm": patch
---

Fixed `pnpm --filter "app[HEAD~1]"` selecting unrelated packages when all their changes matched `--test-pattern`.
