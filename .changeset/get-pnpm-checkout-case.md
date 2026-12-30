---
"get-pnpm": patch
"pnpm": patch
---

On Windows, `readProjectPin` now stops at the directory passed as `root` even when its path uses different capitalization. With `root` set, it no longer picks up a pnpm version from a workspace above that directory [#19472](https://github.com/pnpm/pnpm/pull/19472).
