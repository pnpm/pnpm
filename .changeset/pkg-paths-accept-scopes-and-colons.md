---
"pnpm": patch
---

`pnpm pkg` and `pnpm config` now accept scoped package names and keys with colons in dot-separated paths, such as `dependencies.@babel/core` and `scripts.build:prod`. `pnpm pkg`, `pnpm config set`, and `pnpm config delete` now reject an unquoted key that contains a space, such as `scripts.build prod`. They used to read such a key as two nested fields.
