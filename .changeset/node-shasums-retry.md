---
"pnpm": patch
---

pnpm now retries a failed download of a Node.js release's checksum list and its signature, following the `fetchRetries` settings. A single timeout or server error from the Node.js mirror no longer fails the install [#18937](https://github.com/pnpm/pnpm/issues/18937).
