---
"pnpm": patch
---

`pnpm update --peer` now also moves the peer ranges that `pnpm-lock.yaml` records for injected copies of the updated project. The ranges used to stay behind, and the next `pnpm install --frozen-lockfile` failed with `ERR_PNPM_OUTDATED_LOCKFILE`. A plain `pnpm update` failed the same way with `lockfile.format: v13`.

In a workspace with a shared lockfile, the `package.json` inside an injected copy now also gets the changes that `pnpm add`, `pnpm update`, and `pnpm remove` save.
