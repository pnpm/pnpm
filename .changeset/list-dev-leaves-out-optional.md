---
"pnpm": patch
---

`pnpm list --dev` and `pnpm why --dev` no longer show the project's own `optionalDependencies`, even with `--optional`. They still show the optional dependencies of dev dependencies.
