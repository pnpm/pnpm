---
"pnpm": patch
---

The hint in the `minimumReleaseAge` errors for Cargo crates now names the crate to add to `minimumReleaseAgeExclude`. The hint in the `pnpm edit` error for a package missing from the installed lockfile now names the package. Both hints printed a literal `{name}` or `{part}` placeholder before [#18872](https://github.com/pnpm/pnpm/pull/18872).
