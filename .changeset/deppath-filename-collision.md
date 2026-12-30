---
"@pnpm/core": patch
"@pnpm/dependency-path": patch
"@pnpm/deps.graph-builder": patch
"@pnpm/headless": patch
"pnpm": patch
---

Fixed a bug where two URL, Git, or local path dependencies could share a virtual store directory and load the wrong package. The first install after upgrading relinks affected dependencies without changing the lockfile.
