---
"pnpm": patch
---

`pnpm deploy --dry-run` now fails with `ERR_PNPM_DEPLOY_DRY_RUN` before it writes anything. Before, it ignored the flag and ran a full deploy [#19252](https://github.com/pnpm/pnpm/issues/19252).
