---
"pnpm": patch
---

`pnpm dlx` now runs a local package whose manifest is `package.json5` or `package.yaml`. `pnpm edit`, project-aware global shims, and installs also read these formats from package directories.
