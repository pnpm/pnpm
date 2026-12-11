---
"pnpm": patch
---

`pnpm dlx` now refreshes a cached install when an extensionless pnpmfile setting resolves to a different hook file. Before, editing the `hook.js` that Node loads for a `hook` setting kept serving the install cached before the edit.
