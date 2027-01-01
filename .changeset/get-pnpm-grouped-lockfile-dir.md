---
"get-pnpm": patch
---

`get-pnpm` now reads the locked pnpm version from the directory that `lockfile.dir` sets in `pnpm-workspace.yaml`, and expands environment variables in `lockfile.dir` and `lockfileDir`. A `${NAME}` placeholder whose variable is empty now counts as unset, as it does in pnpm [pnpm/tasks#351](https://github.com/pnpm/tasks/issues/351).
