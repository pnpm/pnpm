---
"pnpm": patch
---

pnpm now installs a Node.js runtime from the lockfile on 32-bit ARM Linux, 32-bit Windows, and little-endian POWER Linux. On these hosts, pnpm found no Node.js download in the lockfile that matched the host.
