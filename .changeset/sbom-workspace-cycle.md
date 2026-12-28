---
"pnpm": patch
---

Fixed `pnpm sbom` listing the root package twice when a workspace project depends on it. SPDX dependency links now point back to the root package.
