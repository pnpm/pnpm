---
"pnpm": major
---

A project now gets a required peer dependency only from its own dependencies, or from the workspace root's dependencies with `resolvePeersFromWorkspaceRoot`. Another workspace project no longer supplies it. With `autoInstallPeers: false`, a required peer that another project supplied is now reported as missing.

`pnpm peers check` no longer warns about resolved peers that a project does not declare, and its JSON output no longer has the `undeclared` array.

A lockfile resolved by an earlier pnpm keeps peers that another project supplied until pnpm resolves it again. Run `pnpm dedupe` to apply the new rule right away.
