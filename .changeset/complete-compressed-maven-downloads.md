---
"@pnpm/pnpr": patch
---

Fixed truncated Maven downloads from an upstream repository. The first download of an artifact failed when the client accepted a compressed response [#19559](https://github.com/pnpm/pnpm/issues/19559).
