---
"pnpm": patch
---

Scripts that run longer than the `TMOUT` environment variable are no longer killed with `SIGKILL` after `TMOUT` seconds [#19149](https://github.com/pnpm/pnpm/issues/19149).
