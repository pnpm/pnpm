---
"pnpm": patch
---

`pnpm dlx` now refreshes a cached install when a pnpmfile setting without a file extension resolves to a different hook file. Before, editing the `hook.js` that Node loads for a `hook` setting kept serving the install cached before the edit [#18841](https://github.com/pnpm/pnpm/pull/18841).
