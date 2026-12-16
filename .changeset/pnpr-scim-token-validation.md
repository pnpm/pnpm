---
"@pnpm/pnpr": patch
---

pnpr now rejects an `auth.scim.token` shorter than 32 characters after trimming surrounding whitespace, as it does for `metrics.token`. A router built in code also rejects a short SCIM token at startup. A configured SCIM token with surrounding whitespace now authenticates the identity provider [#19019](https://github.com/pnpm/pnpm/issues/19019).
