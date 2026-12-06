---
"pnpm": patch
"@pnpm/pnpr": patch
---

Sped up dependency resolution for packages that publish many versions. pnpm now sorts a package's versions once and reuses that order for every dependency that resolves the package.
