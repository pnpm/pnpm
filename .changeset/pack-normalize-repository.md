---
"pnpm": patch
---

`pnpm pack` and `pnpm publish` now write the same `repository` URL as `pnpm pkg fix`. A shorthand such as `owner/repo` or `github:owner/repo` becomes `git+https://github.com/owner/repo.git` in the packed `package.json` [#19339](https://github.com/pnpm/pnpm/issues/19339).
