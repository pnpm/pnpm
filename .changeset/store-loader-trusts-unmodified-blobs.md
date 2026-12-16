---
"@pnpm/esm-loader": patch
"pnpm": patch
---

The experimental store loader no longer hashes every store file it loads. It verifies the hash only of a store file modified after `pnpm install` wrote the store manifest, as `verifyStoreIntegrity` does during installation [#19054](https://github.com/pnpm/pnpm/issues/19054).
