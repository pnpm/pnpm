---
"pnpm": minor
---

`minimumReleaseAgeExclude`, `trustPolicyExclude`, and `sideEffectsCache.exclude` now accept scoped name patterns with exact versions. For example, `@myorg/tool-*@1.2.3` exempts matching packages only at version `1.2.3`. Versioned patterns require a scope without wildcards [#18609](https://github.com/pnpm/pnpm/issues/18609).
