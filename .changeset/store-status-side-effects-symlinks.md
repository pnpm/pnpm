---
"pnpm": patch
---

With the isolated linker, `pnpm store status` no longer reports an untouched package as modified when its cached build output contains symlinks [#19554](https://github.com/pnpm/pnpm/issues/19554).
