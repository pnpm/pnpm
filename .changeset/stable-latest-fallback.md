---
"pnpm": patch
---

A project that uses a stable version of a dependency no longer moves to a prerelease of the next major when `minimumReleaseAge` hides the stable version tagged `latest` and an older stable version is available. This applies to `pnpm update --latest`, `pnpm add <pkg>@latest`, and `pnpm outdated` [#19324](https://github.com/pnpm/pnpm/issues/19324).
