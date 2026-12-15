---
"pnpm": patch
"get-pnpm": patch
---

The pnpm installer now reports "could not be found" for a requested version such as `toString` or `constructor`. Before, it treated these names as found and then crashed [#18985](https://github.com/pnpm/pnpm/issues/18985).
