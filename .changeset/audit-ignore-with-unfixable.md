---
"pnpm": patch
---

`pnpm audit --ignore <GHSA> --ignore-unfixable` now ignores the listed advisories as well as the unfixable ones. Previously, the IDs passed to `--ignore` were dropped. Blank `--ignore` values are no longer saved to `pnpm-workspace.yaml` [#19553](https://github.com/pnpm/pnpm/issues/19553).
