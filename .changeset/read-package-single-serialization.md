---
"pnpm": patch
---

Installs with a `readPackage` hook spend less time in the hook worker. pnpm no longer parses and validates each returned manifest a second time unless a `toJSON` method changes how it serializes [#19052](https://github.com/pnpm/pnpm/issues/19052).
