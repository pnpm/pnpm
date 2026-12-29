---
"pnpm": patch
---

Fixed `pnpm -r list <package> --parseable` omitting a matching workspace dependency when it was visited before its dependents.
