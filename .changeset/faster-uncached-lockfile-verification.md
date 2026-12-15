---
"pnpm": patch
"@pnpm/pnpr": patch
---

Sped up uncached lockfile verification during `pnpm install` when no supply-chain policy such as `minimumReleaseAge` or `trustPolicy` applies to registry packages [pnpm/tasks#330](https://github.com/pnpm/tasks/issues/330).
