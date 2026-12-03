---
"@pnpm/pnpr": minor
---

pnpr now keeps browser sessions in its database. A session outlives a restart and reaches every replica. Signing out, changing the password, or deprovisioning the user ends the session on every replica [#18648](https://github.com/pnpm/pnpm/discussions/18648).
