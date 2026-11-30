---
"pnpm": patch
---

`pnpm remove` and `pnpm link` now preserve lockfile entries for workspace projects missing from disk. `pnpm remove` also applies workspace filters supplied by the `updateConfig` hook [#18579](https://github.com/pnpm/pnpm/issues/18579).
