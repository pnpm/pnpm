---
"@pnpm/esm-loader": patch
"pnpm": patch
---

The experimental store loader now bundles `enhanced-resolve` 5.27.2. Module resolution no longer hangs on alias cycles or symlink loops, and no longer overflows the stack on deep paths.
