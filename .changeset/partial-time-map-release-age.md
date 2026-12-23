---
"pnpm": patch
"@pnpm/pnpr": patch
---

`minimumReleaseAge` now applies to every version the registry dates, even when the registry's `time` field leaves out other versions of the package. Before, one undated version turned off the check for the whole package. pnpm skips the check only when it picks an undated version, and prints a warning when it does [#19295](https://github.com/pnpm/pnpm/issues/19295).
