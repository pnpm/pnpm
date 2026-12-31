---
"pnpm": patch
---

Fixed directory globs in changed-package filters. `pnpm --filter "{packages/**/ui-*}[main]"` now includes changed UI packages directly under `packages` as well as those in nested directories. [#5497](https://github.com/pnpm/pnpm/issues/5497)
