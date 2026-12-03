---
"@pnpm/pnpr": minor
---

The server now installs a missing optional peer only from a version the requesting project's own dependencies resolve, whatever `projectScopedOptionalPeers` value the client sends. The `appliedPolicies` echo reports `projectScopedOptionalPeers: true`.
