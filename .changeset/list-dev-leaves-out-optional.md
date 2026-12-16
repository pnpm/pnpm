---
"pnpm": patch
---

`pnpm list --dev` and `pnpm why --dev` now show `devDependencies` only. They also listed `optionalDependencies`, which belong with `dependencies`, so `--dev` now leaves them out, even with `--optional`.
