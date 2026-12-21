---
"pnpm": minor
---

`pnpm outdated --long` now shows how long ago the latest version of each package from an npm registry was published, in an `Age` column such as `3h` or `2d`. With `--json --long`, each entry's `latestManifest` gets a `publishedAt` timestamp [#15835](https://github.com/orgs/pnpm/discussions/15835).
