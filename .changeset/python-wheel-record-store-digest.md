---
"pnpm": patch
---

Installing Python wheels no longer reads every wheel file a second time to hash it for the installed `RECORD`. pnpm records the digest the store already computed for each unmodified file [#19055](https://github.com/pnpm/pnpm/issues/19055).
