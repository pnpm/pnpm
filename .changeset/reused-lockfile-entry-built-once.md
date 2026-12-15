---
"pnpm": patch
---

Sped up installs and updates that reuse an existing lockfile. pnpm now prepares each reused lockfile entry once, even when many dependents share it [#19063](https://github.com/pnpm/pnpm/issues/19063).
