---
"@pnpm/pnpr": patch
---

Removed the `$anonymous` grant subject. pnpr now refuses it in configuration, grant imports, and the grant endpoints. A stored grant that names `$anonymous` no longer gives access to callers without credentials, and pnpr logs a warning that names the grant.

To keep those packages readable without signing in, give `read` to `$all`. This makes them public to everyone, so choose it only if you intend public access. Otherwise, remove the subject or use `$authenticated`.

`pnpr grants import` now checks the file even when it matches the stored grants.
