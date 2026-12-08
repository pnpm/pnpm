---
"pnpm": minor
---

`pnpm install --filter` accepts a selector that names direct dependencies, such as `--filter ".>eslint"` or `--filter "app>:prod"`. pnpm then installs only those dependencies of the selected projects, from the lockfile. A CI job can install the tools it needs without installing every dependency.
