---
"pnpm": patch
---

`pnpm licenses list --dev` no longer includes the project's own `optionalDependencies`. It still checks optional dependencies of `devDependencies`.
