---
"pnpm": patch
---

Sped up installs and updates that reuse an existing lockfile. pnpm now reads each locked package's metadata once, even when many dependents share it [#19063](https://github.com/pnpm/pnpm/issues/19063).
