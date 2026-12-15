---
"pnpm": patch
---

`pnpm pack` and `pnpm publish` no longer fail with `ENOENT` on Linux when the package contains a file whose name is not valid UTF-8 [#19011](https://github.com/pnpm/pnpm/issues/19011).
