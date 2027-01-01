---
"pnpm": patch
---

`pnpm audit` now reports an advisory that the registry sends without a valid `id`. Previously, the advisory was left out of the report and the audit could pass. Advisories that share an `id` are now all reported too [#19534](https://github.com/pnpm/pnpm/issues/19534).
