---
"pnpm": patch
---

Fixed `pnpm sbom` listing the root package twice in workspace dependency cycles. SPDX dependency links now point back to the root package.
