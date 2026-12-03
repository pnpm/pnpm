---
"@pnpm/run-npm": patch
"pnpm": patch
---

Updated `cross-spawn` to 7.1.2. On Windows, a crafted argument passed to a batch file such as `npm.cmd` could run arbitrary commands [GHSA-ghv9-86vm-4v8m](https://github.com/advisories/GHSA-ghv9-86vm-4v8m).
