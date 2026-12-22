---
"pnpm": minor
---

`patchedDependencies.unused` accepts a new value, `prune`. When a patch matches no installed package, pnpm removes its `patchedDependencies` entry and deletes its patch file. `pnpm update` can now move a dependency past a patched version without failing with `ERR_PNPM_UNUSED_PATCH`.
