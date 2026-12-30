---
"get-pnpm": patch
"pnpm": patch
---

On Windows, `npx get-pnpm` no longer warns that its own executable is in the way when `PNPM_HOME` contains a reference such as `%USERPROFILE%`. The uninstall instructions now show the expanded path [#13236](https://github.com/pnpm/pnpm/issues/13236).
