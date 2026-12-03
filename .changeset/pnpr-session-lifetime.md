---
"@pnpm/pnpr": minor
---

Added the `auth.oidc[].login.sessionLifetime` setting. A browser session authenticates reads for that long, so installs do not need a new sign-in every hour. Writes still need a sign-in from the last hour. pnpr answers a later write with a web login, which `pnpm` and `npm` complete before they repeat the request [#18648](https://github.com/pnpm/pnpm/discussions/18648).

An account now holds at most 16 browser sessions on one pnpr process. A further sign-in ends the session that expires first.
