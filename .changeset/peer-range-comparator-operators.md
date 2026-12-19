---
"pnpm": patch
---

Fixed peer range intersections misparsing explicit `=` comparators and whitespace between a comparator operator and its version, which caused false conflicts or wrong shared ranges in peer diagnostics [#19245](https://github.com/pnpm/pnpm/issues/19245).
