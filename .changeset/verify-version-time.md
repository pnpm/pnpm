---
"pnpm": patch
---

Fixed lockfile verification accepting a package's last modification date as proof of a version's publication time when `minimumReleaseAgeIgnoreMissingTime` was set to `false`.
