---
"pnpm": patch
---

Fixed directory globs in changed-package filters. `pnpm --filter "{packages/**/ui-*}[main]"` now includes changed UI packages directly under `packages` as well as those in nested directories. A changed file whose own name matches the glob no longer selects its package [#5497](https://github.com/pnpm/pnpm/issues/5497).
