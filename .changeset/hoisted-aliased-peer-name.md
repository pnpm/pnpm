---
"pnpm": patch
---

With `nodeLinker: hoisted`, a package no longer gets a nested copy of a peer that a dependency takes under an alias. For example, `typescript@7` installed as `@typescript/native` no longer shadows the project's `typescript@6` [#18971](https://github.com/pnpm/pnpm/issues/18971).
