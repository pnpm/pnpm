---
"get-pnpm": patch
---

`get-pnpm` no longer installs the pnpm version a workspace member pins when the workspace root pins another package manager, such as yarn or npm. The same applies to a project outside the workspace's `packages` that pins another package manager [#18986](https://github.com/pnpm/pnpm/issues/18986).
