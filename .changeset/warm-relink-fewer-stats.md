---
"pnpm": patch
---

Sped up `pnpm install --force` with the global virtual store and the repair of partly imported packages. pnpm now reads each store file's metadata once when checking whether an imported file already matches it.
