---
"pnpm": patch
---

`pnpm token revoke` now rejects empty or blank token identifiers with `ERR_PNPM_TOKEN_KEY_REQUIRED`. Previously, an empty argument such as `pnpm token revoke ""` matched every token prefix and could revoke the only token on an account.
