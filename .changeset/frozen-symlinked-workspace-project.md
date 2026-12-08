---
"pnpm": patch
---

`pnpm install --frozen-lockfile` now accepts a lockfile that links to a workspace project whose directory is a symlink to a location outside the workspace [#18766](https://github.com/pnpm/pnpm/issues/18766).
