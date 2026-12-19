---
"get-pnpm": patch
"pnpm": patch
---

The standalone installer now understands pnpm's `${NAME-default}` and `${NAME:-default}` npmrc environment placeholder fallbacks and backslash-escaped placeholders when reading registry credentials. It treated the fallback expression as part of the variable name and dropped the entry [#19261](https://github.com/pnpm/pnpm/issues/19261).
