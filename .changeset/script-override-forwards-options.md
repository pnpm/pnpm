---
"pnpm": patch
---

When a `package.json` script replaces a built-in command such as `pnpm deploy` or `pnpm rebuild`, the script now receives the options the built-in command accepts, such as `--dry-run` [#18827](https://github.com/pnpm/pnpm/issues/18827).
