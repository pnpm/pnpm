---
"@pnpm/pnpr": patch
---

`pnpr` now runs on Windows when installed from npm. Its bin placeholder no longer carries a `#!/bin/sh` line, so the generated Windows shim no longer runs the native binary through `sh`. A `pnpr.cmd` placeholder also lets the shim reach the Node.js fallback when build scripts are skipped [#18982](https://github.com/pnpm/pnpm/issues/18982).
