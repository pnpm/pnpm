---
"get-pnpm": patch
"pnpm": patch
---

The pnpm npm package no longer switches to a pnpm version pinned by a workspace member when the workspace root pins another package manager, such as yarn or npm. The same applies to a project outside the workspace's `packages` that pins another package manager [#18986](https://github.com/pnpm/pnpm/issues/18986).
