---
"@pnpm/napi": major
---

Removed the `peerDependencyRules` and `dedupePeers` install options. An install reports every unmet peer dependency, and resolves peers as it does with `dedupePeers` off.
