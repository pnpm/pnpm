---
"get-pnpm": patch
"pnpm": patch
---

`npx get-pnpm` now ignores an existing `pnpm-lock.yaml` when the workspace sets `lockfile: false`. It resolves the pnpm version from the range in `devEngines.packageManager`.
