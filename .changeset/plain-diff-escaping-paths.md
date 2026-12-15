---
"pnpm": patch
---

A patch file in plain unified diff format now fails to apply if a `---` or `+++` path is absolute or has `..` as its first component. Before, pnpm dropped that first component and patched a file inside the package [#18962](https://github.com/pnpm/pnpm/issues/18962).
