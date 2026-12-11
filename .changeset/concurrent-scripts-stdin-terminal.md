---
"pnpm": patch
---

Fixed `pnpm -r run` and `pnpm -r exec` hanging in a terminal when scripts that run concurrently read standard input. These scripts now read end of input, as they do with `</dev/null` [#18892](https://github.com/pnpm/pnpm/issues/18892).
