---
"pnpm": patch
---

`pnpm audit` and override selectors now treat a version range that npm's `semver` rejects, such as `01.02.03` or `|| 01.02.03`, as invalid. Such a range no longer counts as covering another range [#18944](https://github.com/pnpm/pnpm/issues/18944).
