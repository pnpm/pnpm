---
"pnpm": major
---

`saveTypes` now defaults to `true`. `pnpm add` automatically saves available `@types/*` packages in `devDependencies` for registry dependencies that do not bundle their own types. Set `saveTypes: false` in `pnpm-workspace.yaml` or pass `--no-save-types` to disable this behavior.
