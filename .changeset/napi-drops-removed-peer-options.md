---
"@pnpm/napi": major
---

Removed the `peerDependencyRules`, `dedupePeers`, and `dedupePeerDependents` install options. An install reports every unmet peer dependency, and resolves peers as it does with `dedupePeers` and `dedupePeerDependents` off.
