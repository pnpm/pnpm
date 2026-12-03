---
"@pnpm/pnpr": minor
---

A browser session now authenticates reads for 30 days, so installs do not need a new sign-in every hour. The new `auth.oidc[].login.sessionLifetime` setting changes that time. Writes still need a sign-in from the last hour. pnpr answers a later write with a web login, which `pnpm` and `npm` complete before they repeat the request [#18648](https://github.com/pnpm/pnpm/discussions/18648).

An account now holds at most 16 browser sessions on one pnpr process, and a process 16,384. A sign-in past either limit ends the session that expires first.
