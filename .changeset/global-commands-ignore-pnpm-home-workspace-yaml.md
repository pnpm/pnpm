---
"pnpm": major
---

Commands that act on global packages, such as `pnpm add -g`, no longer read settings from a `pnpm-workspace.yaml` in the pnpm home directory. pnpm prints a warning when that file exists. Move its settings to the global `config.yaml`: settings for global packages go under `globalPackagesConfig`, and machine settings such as `storeDir` go at the top level. `globalShims` is now read only from the global `config.yaml` and the `PNPM_CONFIG_GLOBAL_SHIMS` environment variable [pnpm/tasks#321](https://github.com/pnpm/tasks/issues/321).
