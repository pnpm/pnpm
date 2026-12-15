---
"pnpm": patch
---

The `@pnpm/wasm` build of pnpm now closes files that a command opened in descriptors 0, 1, or 2 when the command exits. It no longer closes an inherited standard stream that the command moved to a higher descriptor [#18987](https://github.com/pnpm/pnpm/issues/18987).
