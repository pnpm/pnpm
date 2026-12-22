---
"pnpm": patch
---

pnpm no longer copies a bin's shebang into the shims in `node_modules/.bin` if the shebang contains characters a shell would interpret, such as `$`, `;`, `&`, or quotes. Such a bin runs with the runtime its file extension implies, or is executed directly [#19247](https://github.com/pnpm/pnpm/issues/19247).
