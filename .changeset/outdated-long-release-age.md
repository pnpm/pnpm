---
"pnpm": minor
---

`pnpm outdated --long` now shows how many minutes ago the latest version of each package from an npm registry was published, in an `Age (minutes)` column. With `--json --long`, each entry's `latestManifest` gets a `publishedAt` timestamp [#15835](https://github.com/orgs/pnpm/discussions/15835).
