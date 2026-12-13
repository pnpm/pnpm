---
"pnpm": patch
---

`pnpm audit --fix=override` now updates an existing override that still pins a vulnerable package to a vulnerable version. Before, that override could outrank the added one, so the vulnerability stayed after `pnpm install` [#18877](https://github.com/pnpm/pnpm/issues/18877).
