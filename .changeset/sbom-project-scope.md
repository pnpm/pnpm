---
"pnpm": patch
---

Fixed `pnpm sbom --filter` and `pnpm sbom --split` omitting the CycloneDX development marker when another project uses the same package at runtime.
