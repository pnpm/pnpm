---
"pnpm": minor
---

`pnpm fetch --filter` and `--filter-prod` now resolve path and graph selectors such as `{packages/app}...` from `pnpm-lock.yaml` when the workspace uses a shared lockfile. A filtered fetch no longer needs the projects' `package.json` files on disk, so a Docker build can fetch dependencies after copying only the lockfile [#16441](https://github.com/orgs/pnpm/discussions/16441).
