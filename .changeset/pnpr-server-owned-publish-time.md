---
"@pnpm/pnpr": patch
---

pnpr now ignores the `time` field of a publish request and of a package-document update. The registry clock sets each new version's publish time and the package's `created` and `modified` times, so a publisher can no longer backdate a release to get past `minimumReleaseAge` [#18974](https://github.com/pnpm/pnpm/issues/18974).
