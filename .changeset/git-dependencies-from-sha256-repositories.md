---
"pnpm": patch
---

Git dependencies from repositories that use the SHA-256 object format now install. pnpm rejected their 64-character commit hashes as invalid [#19178](https://github.com/pnpm/pnpm/issues/19178).
