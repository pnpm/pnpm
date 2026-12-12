---
"pnpm": minor
---

`pnpm fetch --filter` and `--filter-prod` can now resolve path and graph selectors directly from `pnpm-lock.yaml` when the workspace uses a shared lockfile. Filtered fetches now work without `package.json` files on disk, facilitating easier Docker builds and dependency-only installs from sparse checkouts [#16441](https://github.com/orgs/pnpm/discussions/16441).
