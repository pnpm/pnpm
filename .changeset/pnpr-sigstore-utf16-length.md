---
"@pnpm/pnpr": patch
---

pnpr now accepts a provenance bundle from `npm publish` when the bundle contains non-ASCII characters. npm declares the bundle's length in UTF-16 code units, and pnpr rejected it with a length mismatch [#19273](https://github.com/pnpm/pnpm/issues/19273).
