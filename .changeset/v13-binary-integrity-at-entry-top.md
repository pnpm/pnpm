---
"pnpm": patch
---

With `lockfile.format: v13`, a package's `integrity` and registry `revision` are fields of the package entry, not of its `resolution`. This now includes a runtime's archive and a package with a registry revision. A runtime with an archive per platform records each archive's `integrity` in its variant, beside the archive's `resolution`.
