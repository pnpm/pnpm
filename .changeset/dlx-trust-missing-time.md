---
"pnpm": patch
---

`pnpm dlx` no longer reuses a cached package after `minimumReleaseAgeIgnoreMissingTime` changes while `trustPolicy: no-downgrade` is active and `minimumReleaseAge` is off.
