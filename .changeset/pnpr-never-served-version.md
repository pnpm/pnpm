---
"@pnpm/pnpr": patch
---

When `minimumReleaseAge` is too long for a version ever to be old enough, pnpr refuses its tarball with a message saying the version is never served. The message said the upstream records no publish time for the version before.
