---
"pnpm": patch
"@pnpm/pnpr": patch
---

A `!` entry in `minimumReleaseAgeExclude`, `trustPolicyExclude`, or `sideEffectsCache.exclude` now takes a package out of the names and patterns in the same list. Previously, `['myorg-*', '!myorg-risky']` exempted every package, `myorg-risky` included. A negated scoped name such as `!@myorg/risky` is accepted, and a negated entry with versions is an error.
