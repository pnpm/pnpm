---
"@pnpm/pnpr": minor
---

pnpr now keeps browser sessions in its database. A session outlives a restart, and every replica accepts it within about ten seconds of the sign-in. Signing out or changing the password ends the session on every replica [#18648](https://github.com/pnpm/pnpm/discussions/18648).
