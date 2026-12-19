---
"pnpm": patch
---

Explicit `=` comparators and whitespace between a comparator operator and its version are now parsed correctly when intersecting peer ranges, so peer diagnostics no longer report false conflicts or wrong shared ranges [#19245](https://github.com/pnpm/pnpm/issues/19245).
