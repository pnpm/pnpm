---
"get-pnpm": patch
"pnpm": patch
---

On Windows, `readProjectPin` now stops at the checkout root even when its path uses different capitalization. It no longer picks up a pnpm version from a workspace above that root [#19472](https://github.com/pnpm/pnpm/pull/19472).
