---
"pnpm": patch
---

With `minimumReleaseAgeIgnoreMissingTime: false`, pnpm now checks each version's publication time even when the package's last modification date is older than the cutoff.
