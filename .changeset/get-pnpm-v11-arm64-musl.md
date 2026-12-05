---
"get-pnpm": patch
"pnpm": patch
---

`get-pnpm` now stops with a clear error when asked to install a pnpm version below 12 on arm64 musl Linux, such as Alpine on ARM. Those versions have no working executable for that platform. The error suggests installing the `pnpm` package with npm, or running `npx get-pnpm 12` [#10443](https://github.com/pnpm/pnpm/issues/10443).
