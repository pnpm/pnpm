---
"@pnpm/pnpr": patch
---

The npm attestations endpoint now refuses an upstream package version that `minimumReleaseAge` holds back or that the OSV database marks vulnerable, as the tarball routes do [#18976](https://github.com/pnpm/pnpm/issues/18976).
