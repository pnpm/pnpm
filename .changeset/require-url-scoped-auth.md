---
"pnpm": major
---

pnpm now fails with `ERR_PNPM_UNSCOPED_AUTH` when a `.npmrc`, `auth.ini`, or the command line sets `_authToken`, `_auth`, `username`, `_password`, `tokenHelper`, `cert`, or `key` without a registry URL in the key. The error names the key to write, such as `//registry.npmjs.org/:_authToken`. Before, pnpm sent the setting to the registry declared in the same file, or to npmjs, and printed a deprecation warning.
