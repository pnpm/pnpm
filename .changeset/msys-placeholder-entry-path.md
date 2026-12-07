---
"pnpm": patch
---

When pnpm's build scripts were skipped, `node_modules/.bin/pnpm` now runs under Git Bash and other MSYS shells with argument conversion turned off by `MSYS_NO_PATHCONV=1` or `MSYS2_ARG_CONV_EXCL`, and under Cygwin. pnpm passes Node.js a Windows path to its entry point there [#18751](https://github.com/pnpm/pnpm/issues/18751).
