---
"pnpm": patch
"@pnpm/pnpr": patch
---

`pnpm install --update-checksums` now checks package checksums with the registry even when `minimumReleaseAge` is set or `resolutionMode` is `time-based` or `lowest-direct`. It could write outdated checksums from cached metadata to the lockfile [#19543](https://github.com/pnpm/pnpm/issues/19543).
