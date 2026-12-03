---
"pnpm": major
---

A project now gets a missing optional peer dependency only if its own dependencies install a version of it. The workspace root's dependencies also count with `resolvePeersFromWorkspaceRoot`. A version that only another workspace project installs no longer counts, even with `dedupePeerDependents: true`. The `projectScopedOptionalPeers` setting is removed [#16666](https://github.com/orgs/pnpm/discussions/16666).

A lockfile resolved by an earlier pnpm keeps optional peers that another project supplied until pnpm resolves it again. Run `pnpm dedupe` to apply the new rule right away.
