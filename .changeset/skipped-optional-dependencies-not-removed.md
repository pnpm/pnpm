---
"pnpm": patch
---

The install summary no longer reports optional dependencies for other platforms as removed. `pnpm add`, `pnpm update`, and `pnpm remove` listed and counted them although they were never installed.
