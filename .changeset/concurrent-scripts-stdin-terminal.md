---
"pnpm": patch
---

Fixed `pnpm -r run` and `pnpm -r exec` hanging in a terminal when scripts that run concurrently read standard input. These scripts now get an empty pipe as standard input, not the terminal [#18892](https://github.com/pnpm/pnpm/issues/18892).
