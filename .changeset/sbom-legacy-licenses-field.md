---
"pnpm": patch
---

`pnpm sbom` now reports the license of a linked workspace project that declares it in the legacy `licenses` array or as a `license` object. A dependency or linked workspace project whose `license` is an empty string no longer gets an empty license name in the SBOM [#19103](https://github.com/pnpm/pnpm/issues/19103).
