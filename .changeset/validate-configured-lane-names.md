---
"pnpm": patch
---

`pnpm version` and the other versioning commands now reject a lane name in `versioning.lanes` that is empty, purely numeric, or contains characters other than alphanumerics and hyphens. Such names produced invalid prerelease versions [#18955](https://github.com/pnpm/pnpm/issues/18955).
