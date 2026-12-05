---
"pnpm": patch
---

`pnpm audit --ignore` and `pnpm audit --ignore-unfixable` now print the advisories that remain after saving the ignored IDs, and `--json` works with them. Previously the command could exit with code 1 without showing which vulnerabilities caused it [#18704](https://github.com/pnpm/pnpm/issues/18704).
