---
"pnpm": patch
---

`pnpm sbom` now reports the license of a dependency that declares it in the legacy `licenses` array or as a `license` object, as `pnpm licenses` does [#19103](https://github.com/pnpm/pnpm/issues/19103).
