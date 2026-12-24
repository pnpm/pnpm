---
"@pnpm/fetching.tarball-fetcher": patch
"pnpm": patch
---

When installing a Git dependency, pnpm now checks the selected package for build scripts. A `binding.gyp` excluded from the package no longer triggers a build approval request [#19333](https://github.com/pnpm/pnpm/issues/19333).
