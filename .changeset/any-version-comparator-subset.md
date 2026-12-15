---
"pnpm": patch
---

pnpm no longer treats a range that admits a `0.0.0` prerelease, such as `* 0.0.0-0`, as covered by `*` or `>=0.0.0`. This affects how overrides with version ranges are ranked by specificity and which audit patch ranges count as covered [#18966](https://github.com/pnpm/pnpm/issues/18966).
