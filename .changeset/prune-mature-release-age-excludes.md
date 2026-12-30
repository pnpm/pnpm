---
"pnpm": minor
---

`minimumReleaseAgeExcludePrune: true` and `agePolicy.unused: prune` now also remove an exact version from the exclusion list once it is older than `minimumReleaseAge`. pnpm keeps the entry if it cannot determine when the version was published [#19445](https://github.com/orgs/pnpm/discussions/19445).
