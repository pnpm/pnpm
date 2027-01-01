---
"pnpm": patch
---

pnpm now calls a custom resolver's `canResolve` separately for dependencies that share a name and specifier but differ in `optional`, `injected`, or `prevSpecifier`. Previously, the answer for the first dependency was reused for the others [#19558](https://github.com/pnpm/pnpm/issues/19558).
