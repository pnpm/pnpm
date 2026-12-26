---
"pnpm": patch
"@pnpm/pnpr": patch
---

`pnpm install` now installs or reports a missing peer dependency of a package that is only reached through a dependency cycle. Such a peer was left out of `node_modules`, and `strictPeerDependencies` did not fail the install [#19314](https://github.com/pnpm/pnpm/issues/19314).
