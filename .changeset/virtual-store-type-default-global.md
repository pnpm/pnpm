---
"pnpm": major
---

Changed the default value of `virtualStoreType` from `project` to `global` (equivalent to `enableGlobalVirtualStore: true`). Installs now link dependencies from the shared global virtual store under `<store-path>/links`. Previously, installs created a per-project virtual store inside `node_modules/.pnpm`. Set `virtualStoreType: project` in `pnpm-workspace.yaml` to keep the per-project virtual store layout.
