---
"@pnpm/exec.esm-node-path-loader": patch
"pnpm": patch
---

With the global virtual store, an entry point in a `"type": "module"` package now stays with the ESM loader that resolved it. `node --loader=ts-node/esm src/index.ts` runs again in a script [#18736](https://github.com/pnpm/pnpm/issues/18736).
