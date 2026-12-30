---
"pnpm": patch
---

`pnpm pkg` and `pnpm config` now accept scoped package names and keys with colons in dot-separated paths, such as `dependencies.@babel/core` and `scripts.build:prod`. An unquoted key that contains a space, such as `scripts.build prod`, is now an error. `pnpm pkg set` and `pnpm config set` used to split such a key into two nested fields.
