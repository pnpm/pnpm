---
"pnpm": patch
---

When `minimumReleaseAgeStrict` is in effect, `pnpm install` no longer downloads a version that is too new before it rejects the version or asks you to approve it. pnpm still downloads the version early if it needs the archive to write the lockfile, for example when the registry provides no integrity [#19448](https://github.com/pnpm/pnpm/issues/19448).
