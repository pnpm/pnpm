---
"pnpm": patch
---

With `nodeLinker: hoisted`, a package no longer gets a nested copy of a peer when the project installs that peer under an alias. For example, `typescript` installed as `npm:@typescript/typescript6@6` is no longer shadowed by `typescript@7` installed as `@typescript/native` [#19266](https://github.com/pnpm/pnpm/issues/19266).
