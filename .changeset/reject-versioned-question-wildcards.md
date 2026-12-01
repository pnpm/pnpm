---
"pnpm": patch
---

pnpm now rejects `?` wildcards in package names that specify exact versions in `minimumReleaseAgeExclude` and `trustPolicyExclude`. List each package name explicitly to exempt only those versions [#18609](https://github.com/pnpm/pnpm/issues/18609).
