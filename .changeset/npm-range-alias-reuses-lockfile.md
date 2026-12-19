---
"pnpm": patch
---

A dependency declared as an `npm:` range without a package name, such as `"foo": "npm:^1.0.0"`, now reuses its locked version from the lockfile [#19242](https://github.com/pnpm/pnpm/issues/19242).
