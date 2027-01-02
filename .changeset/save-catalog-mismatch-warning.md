---
"pnpm": patch
---

`pnpm add` with `--save-catalog`, `--save-catalog-name` or the `saveCatalogName` setting now prints a warning when the catalog already has another version of the package and the dependency is saved with its own version instead.
