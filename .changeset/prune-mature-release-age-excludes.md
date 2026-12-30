---
"pnpm": minor
---

`minimumReleaseAgeExcludePrune: true` and `agePolicy.unused: prune` now also remove an exact version from the exclusion list once it is older than `minimumReleaseAge`. pnpm keeps the entry if it cannot determine when the version was published. An install with a frozen lockfile does not remove versions because of their age [#19445](https://github.com/orgs/pnpm/discussions/19445).
