---
"@pnpm/pnpr": patch
---

pnpr now looks up the shared build artifacts of up to 16 dependencies at a time. An install that checks the artifact cache for many dependencies no longer waits for one object storage round trip after another [#19048](https://github.com/pnpm/pnpm/issues/19048).
