---
"@pnpm/tarball-fetcher": patch
"pnpm": patch
---

Fixed `pnpm install` hanging when a tarball download stops receiving data. The download now times out after `fetch-timeout` milliseconds of inactivity and retries according to `fetch-retries` [#18540](https://github.com/pnpm/pnpm/issues/18540).
