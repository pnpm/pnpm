---
"pnpm": patch
---

The `@pnpm/wasm` build of pnpm no longer treats piped or redirected output as a terminal. Output sent to a file or a pipe has no progress redraws or colors, as with the native build [#18734](https://github.com/pnpm/pnpm/issues/18734).
