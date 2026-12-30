---
"get-pnpm": patch
---

On Windows, `readProjectPin` now stops at the checkout root even when its path uses different capitalization. It no longer picks up a pnpm version from a workspace above that root.
