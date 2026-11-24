---
"pnpm": patch
---

pnpm now checks the signature on a Bun release's checksum list against the Bun release key before it installs a Bun runtime. A `tools.bun.mirror` must serve each release's `SHASUMS256.txt.asc`.
