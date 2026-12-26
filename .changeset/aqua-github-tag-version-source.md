---
"pnpm": minor
---

`aqua:` tools whose registry entry sets `version_source: github_tag`, such as `aqua:golang/go`, now resolve from GitHub repository tags and git tag references. `minimumReleaseAgeIgnoreMissingTime` controls whether undated tool versions pass `minimumReleaseAge` or fail resolution with `ERR_PNPM_MISSING_TIME`.
