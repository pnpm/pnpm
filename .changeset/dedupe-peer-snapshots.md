---
"pnpm": patch
---

Fixed `pnpm install` adding unused peer snapshots back to the lockfile after a filtered install with `dedupePeers` enabled [#19392](https://github.com/pnpm/pnpm/issues/19392).
