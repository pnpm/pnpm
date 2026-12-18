---
"pnpm": patch
---

`pnpm sbom` now uses only the author's name when `package.json` lists the author as `Name <email> (url)`. The CycloneDX author name and SPDX `supplier` previously included the email address and URL.
