---
"pnpm": minor
---

Added `--gather-license-texts` to `pnpm sbom --sbom-format cyclonedx`. The flag attaches the license texts found in each installed package as CycloneDX license evidence on the dependency's component. The declared license stays unchanged. A package without a license file, and a run with `--lockfile-only`, produces no evidence [#18413](https://github.com/pnpm/pnpm/discussions/18413).
