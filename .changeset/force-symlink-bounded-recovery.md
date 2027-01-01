---
"pnpm": patch
---

pnpm no longer crashes with a stack overflow when it cannot create a dependency link because the link path stays missing or occupied. It now reports an error [#19551](https://github.com/pnpm/pnpm/issues/19551).
