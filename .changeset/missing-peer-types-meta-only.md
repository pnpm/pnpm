---
"pnpm": patch
---

With `addMissingPeerTypes`, pnpm now also adds the matching `@types` package for optional peers that a package declares only in `peerDependenciesMeta`. Before, `pnpm install` and `pnpm dedupe` could keep rewriting `pnpm-lock.yaml` for such packages [#19523](https://github.com/pnpm/pnpm/issues/19523).
