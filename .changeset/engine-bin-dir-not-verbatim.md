---
"pnpm": patch
---

On Windows, the first install of a `packageManager`-pinned pnpm no longer puts its `bin` directory on PATH as a `\\?\` path. Preparing a git-hosted dependency whose scripts call `pnpm` failed on that first run [#19271](https://github.com/pnpm/pnpm/issues/19271).
