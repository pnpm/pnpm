---
"@pnpm/pnpr": minor
---

An npm upstream registry accepts `minimumReleaseAge` and `minimumReleaseAgeExclude`. Versions published more recently than the minimum age are hidden from the package metadata, and their tarballs are refused. A dist-tag that pointed to a hidden version moves to the version it pointed to at the cutoff when pnpr recorded it, and otherwise to an older version by the rule pnpm applies for its own `minimumReleaseAge`. With OSV checks on, the exact version an advisory names as its fix is served at any age [#17964](https://github.com/orgs/pnpm/discussions/17964).
