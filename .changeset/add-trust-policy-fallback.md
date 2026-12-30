---
"pnpm": patch
---

`pnpm add` now skips versions that `trustPolicy: no-downgrade` rejects and saves the newest matching version that passes. Previously, `pnpm add <package>` and `pnpm add <package>@<range>` failed if the newest match was a trust downgrade [#19461](https://github.com/pnpm/pnpm/issues/19461).

pnpm now prints a warning that names the versions it skipped because of `trustPolicy: no-downgrade`.
