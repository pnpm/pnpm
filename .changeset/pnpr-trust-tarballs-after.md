---
"@pnpm/pnpr": minor
---

`pnpr` now serves a cached npm tarball without refreshing expired package metadata when the upstream still listed the version 24 hours after it was published. The new `trustTarballsAfter` upstream setting changes this period. It replaces `immutableTarballs`. Use `trustTarballsAfter: 0s` where you had `immutableTarballs: true`, or `trustTarballsAfter: never` to always refresh expired metadata first [pnpm/pnpm discussion 18652](https://github.com/orgs/pnpm/discussions/18652).
