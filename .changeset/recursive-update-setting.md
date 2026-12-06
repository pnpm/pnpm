---
"pnpm": minor
---

`pnpm update` now respects a `recursiveUpdate` setting in `pnpm-workspace.yaml`. When set to `true`, `pnpm update` operates on every workspace project without needing the `-r` / `--recursive` flag.
