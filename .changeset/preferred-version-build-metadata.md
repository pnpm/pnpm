---
"pnpm": patch
---

A dependency pinned to an exact version with build metadata, such as `1.0.0+build`, now makes pnpm prefer `1.0.0` when it resolves other ranges of the same package [#19022](https://github.com/pnpm/pnpm/issues/19022).
