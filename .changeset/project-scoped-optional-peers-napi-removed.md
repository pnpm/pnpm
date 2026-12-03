---
"@pnpm/napi": major
---

Removed the `projectScopedOptionalPeers` install option. A project now gets a missing optional peer only from its own dependencies, or from the workspace root's dependencies when `resolvePeersFromWorkspaceRoot` is on.
