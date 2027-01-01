---
"pnpm": patch
"@pnpm/pnpr": patch
---

pnpm now rejects a lockfile that records a remote binary archive as the source of a `file:` dependency. The install fails with `ERR_PNPM_RESOLUTION_SHAPE_MISMATCH` without downloading that archive [#19539](https://github.com/pnpm/pnpm/issues/19539).
