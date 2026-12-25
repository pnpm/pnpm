---
"pnpm": patch
---

A `!` entry in `minimumReleaseAgeExclude`, `trustPolicyExclude`, or `sideEffectsCache.exclude` now removes a package from the entries before it. Previously, `['myorg-*', '!myorg-risky']` exempted every package, `myorg-risky` included. A negated scoped name such as `!@myorg/risky` is accepted, and a negated entry with versions is an error.
