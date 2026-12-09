---
"pnpm": patch
---

`pnx crate:<name>`, `pnpm add -g crate:<name>`, and `crate:` development dependencies now skip crate releases younger than `minimumReleaseAge`. pnpm reads the publish time from the Cargo index, and `minimumReleaseAgeExclude`, `minimumReleaseAgeStrict`, and `minimumReleaseAgeIgnoreMissingTime` apply as they do to npm packages.
