---
"@pnpm/pnpr": minor
---

The shared side-effects cache accepts compatibility tags without the Node.js dimension, such as `pnpm:v1:linux-x64-glibc2.44`. pnpm publishes and looks up these tags for a project that sets `sideEffectsCache.key.excludeNodeVersion`.
