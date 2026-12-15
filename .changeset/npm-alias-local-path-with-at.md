---
"pnpm": patch
---

pnpm now recognizes an `npm:` alias of a local `file:` or `link:` path that contains `@`, such as `npm:foo@file:../pkg@1.tgz`, as a local dependency. The workspace containment and non-local subdependency checks now apply to it [#18959](https://github.com/pnpm/pnpm/issues/18959).
