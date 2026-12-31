---
"pnpm": patch
---

Fixed `pnpm pack` inserting the local version into explicit peer ranges such as `workspace:>= 1.2.3` and `workspace:=1.2.3`.
