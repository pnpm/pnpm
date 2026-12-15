---
"pnpm": patch
---

The `@pnpm/wasm` build of pnpm no longer aborts when a host resource fails to close. The failure is reported as a close error [#18990](https://github.com/pnpm/pnpm/issues/18990).
