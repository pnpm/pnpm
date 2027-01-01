---
"pnpm": patch
"@pnpm/pnpr": patch
---

`minimumReleaseAgeExclude` entries that name an exact version, such as `acme@1.1.0`, now apply to a version published after pnpm last cached the package's metadata. pnpm did not see the new version until the cached metadata was older than `minimumReleaseAge` [#19544](https://github.com/pnpm/pnpm/issues/19544).
