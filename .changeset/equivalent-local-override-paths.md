---
"pnpm": patch
---

`pnpm install --frozen-lockfile` no longer reports an `overrides` mismatch when a `file:`, `link:`, or `workspace:` override is respelled as an equivalent path, such as `./packages/extra/../dep` for `./packages/dep` [#18782](https://github.com/pnpm/pnpm/issues/18782).
