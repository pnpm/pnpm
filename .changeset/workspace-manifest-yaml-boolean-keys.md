---
"pnpm": patch
---

Fixed editing `pnpm-workspace.yaml` failing when an `overrides` key or catalog entry uses a YAML 1.1 boolean word such as `yes`, `no`, `on`, `off`, `true`, or `false` as a package name [#19240](https://github.com/pnpm/pnpm/issues/19240).
