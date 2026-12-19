---
"pnpm": patch
---

A bin's shebang that contains characters other than letters, digits, spaces, and `/._+-=:,` is no longer copied into the shims in `node_modules/.bin`. Such a bin runs with the runtime its file extension implies, or is executed directly [#19247](https://github.com/pnpm/pnpm/issues/19247).
