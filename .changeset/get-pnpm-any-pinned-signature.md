---
"pnpm": patch
"get-pnpm": patch
---

The pnpm installer now accepts a package if any of its npm registry signatures from a trusted, unexpired key verifies. Before, it checked only the first such signature, so a package signed during an npm key rotation could fail with "expired" or "is not valid" [#18941](https://github.com/pnpm/pnpm/issues/18941).
