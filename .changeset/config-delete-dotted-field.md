---
"pnpm": patch
---

`pnpm config delete` now removes a field named by a dotted key, such as `pnpm config delete globalPackagesConfig.virtualStoreType`, from `config.yaml` and `pnpm-workspace.yaml`. Deleting a field that is not present succeeds without changing the file.
