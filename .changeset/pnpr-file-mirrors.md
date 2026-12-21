---
"@pnpm/pnpr": minor
---

pnpr can now mirror download servers, such as the Node.js and Bun release servers. Declare an upstream with `ecosystem: files` and point pnpm's `tools` mirrors or node-gyp's `disturl` at it. With `checksums: SHASUMS256.txt`, pnpr verifies listed files against the upstream's checksums and caches them.
