---
"pnpm": patch
---

`pnpm audit --fix=update` now also updates a package that only accepts vulnerable versions of its dependency, if a newer version within its declared range accepts a safe one [#19322](https://github.com/pnpm/pnpm/issues/19322).
