---
"@pnpm/pnpr": patch
---

A repeated read of a hosted packument now reuses the rendered response without hashing the stored document. Warm reads of large hosted packuments use less CPU [#19045](https://github.com/pnpm/pnpm/issues/19045).
