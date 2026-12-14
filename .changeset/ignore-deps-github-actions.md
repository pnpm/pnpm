---
"pnpm": patch
---

`update.ignoreDeps` now applies to GitHub Actions checked by `pnpm outdated` and `pnpm update` with `--include-github-actions` or `update.githubActions`. A pattern such as `actions/checkout` or `actions/*` holds the matching actions at their current versions [#18921](https://github.com/pnpm/pnpm/issues/18921).
