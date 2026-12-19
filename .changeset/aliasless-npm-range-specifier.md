---
"pnpm": patch
---

Fixed aliasless `npm:` range specifiers such as `"my-alias": "npm:^1.0.0"` being handled as a package named `^1.0.0`, so lockfile reuse and satisfying-entry checks recognize the declared alias [#19242](https://github.com/pnpm/pnpm/issues/19242).
