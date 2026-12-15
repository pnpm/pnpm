---
"pnpm": patch
---

Exact versions in `minimumReleaseAgeExclude`, `trustPolicyExclude`, and the other package-and-version settings are now validated like npm's `semver.valid`. A loose spelling such as `foo@01.2.3` or `foo@1.2.3alpha` now fails with `ERR_PNPM_INVALID_VERSION_UNION`. Previously, pnpm silently rewrote it to a different version [#18958](https://github.com/pnpm/pnpm/issues/18958).
