---
"pnpm": minor
---

pnpm now shows "Resolving peer dependencies..." below the install progress line while it resolves peer dependencies. In a large workspace this can take several seconds after the resolved count stops changing. The ndjson reporter marks this phase with the new `peer_resolution_started` and `peer_resolution_done` stages.
