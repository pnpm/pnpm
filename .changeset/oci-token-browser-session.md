---
"@pnpm/pnpr": patch
---

With `oci.bearerAuth: true`, `docker` and other container clients can now pull and push with an OIDC browser session as the password. The `/v2/token` endpoint issued tokens for such a session that every later request refused. A session past its write window can only pull [#19562](https://github.com/pnpm/pnpm/issues/19562).
