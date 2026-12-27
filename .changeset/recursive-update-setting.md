---
"pnpm": minor
---

`pnpm update` now supports a `recursiveUpdate` setting (also settable via the `PNPM_CONFIG_RECURSIVE_UPDATE` env var or `--recursive-update` flag) that makes an unfiltered workspace update operate recursively across all workspace projects. The setting only takes effect inside a real workspace (when a `pnpm-workspace.yaml` is present); an explicit `-r` / `--recursive` flag retains its existing behavior.
