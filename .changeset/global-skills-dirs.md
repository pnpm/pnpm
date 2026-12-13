---
"pnpm": minor
---

`skills.dirs` can now be set in the global `config.yaml`, with `PNPM_CONFIG_SKILLS_DIRS`, or with `--config.skills.dirs`. Set it to `[]` to turn agent skills off on your machine, so installs stop listing skills that await approval [#18863](https://github.com/pnpm/pnpm/discussions/18863).

`pnpm approve` now saves the chosen agent skill directories in the global `config.yaml`. A project's `pnpm-workspace.yaml` may only set `skills.dirs: []`, which turns agent skills off for the project. pnpm ignores a non-empty list there and prints a warning.
