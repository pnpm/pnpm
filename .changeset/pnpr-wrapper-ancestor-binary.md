---
"@pnpm/pnpr": patch
---

The `@pnpm/pnpr` npm package now looks for its native binary only in the platform package installed with it. It no longer runs a platform package found in a `node_modules` directory of a parent project [#18981](https://github.com/pnpm/pnpm/issues/18981).
