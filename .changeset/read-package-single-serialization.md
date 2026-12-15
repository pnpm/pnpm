---
"pnpm": patch
---

Installs with a `readPackage` hook spend less time in the hook worker. pnpm now validates each returned manifest while serializing it, so it no longer parses the manifest back and validates it a second time [#19052](https://github.com/pnpm/pnpm/issues/19052).
