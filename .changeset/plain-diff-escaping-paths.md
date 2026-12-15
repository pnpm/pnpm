---
"pnpm": patch
---

A patch file in plain unified diff format that names a path starting with `..` or `/` now fails to apply. pnpm used to drop that first component and patch a file inside the package [#18962](https://github.com/pnpm/pnpm/issues/18962).
