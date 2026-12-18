---
"pnpm": patch
---

`pnpm sbom` names an author written in npm's `Name <email> (url)` string form by the name alone, as pnpm 11 did and as the object form already is. The email and URL no longer end up in the CycloneDX author name or the SPDX `supplier`.
