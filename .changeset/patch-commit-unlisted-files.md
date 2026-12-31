---
"pnpm": patch
---

`pnpm patch-commit` no longer deletes files that you did not touch. Some published packages contain files that pnpm would leave out when packing them, such as `CHANGELOG.md`. The generated patch deleted those files and dropped your edits to them [#19520](https://github.com/pnpm/pnpm/pull/19520).
