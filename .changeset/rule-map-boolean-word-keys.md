---
"pnpm": patch
---

`pnpm` no longer fails to read `pnpm-workspace.yaml` when a package key under `patchedDependencies.rules` or `permissions.rules` is a YAML boolean word such as `on`, `yes`, or `true`.
