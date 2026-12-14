---
"pnpm": patch
---

`pnpm install` now warns when several overrides with different values match the same dependency and none of them is more specific than the others. The warning names the override pnpm applied, which is the first one in `overrides`. The overrides that lost are no longer reported as matching no dependency [#18876](https://github.com/pnpm/pnpm/issues/18876).
