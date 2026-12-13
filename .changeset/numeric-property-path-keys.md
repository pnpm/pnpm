---
"pnpm": patch
---

`pnpm config` and `pnpm pkg get` now look up a numeric segment of a property path under the key JavaScript gives that number, such as `1e+21` for `[1000000000000000000000]` and `1.5` for `[1.5]` [#18872](https://github.com/pnpm/pnpm/pull/18872).
