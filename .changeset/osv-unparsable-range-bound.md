---
"@pnpm/pnpr": patch
---

An OSV range with a version bound pnpr cannot parse is now skipped as a whole. Before, a malformed `fixed` or `last_affected` bound left the range open-ended, so every later version of the package was reported as vulnerable [#18978](https://github.com/pnpm/pnpm/issues/18978).
