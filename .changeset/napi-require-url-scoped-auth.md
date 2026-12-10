---
"@pnpm/napi": major
---

Commands now reject with `ERR_PNPM_UNSCOPED_AUTH` when a `.npmrc` or `auth.ini` sets `_authToken`, `_auth`, `username`, `_password`, `tokenHelper`, `cert`, or `key` without a registry URL in the key. Before, the setting was sent to the registry declared in the same file, or to npmjs, with a deprecation warning.
