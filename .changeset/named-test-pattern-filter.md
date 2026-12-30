---
"pnpm": patch
---

Fixed `pnpm --filter "app[HEAD~1]" --test-pattern "**/test/**"` selecting unrelated packages when only their test files changed.
