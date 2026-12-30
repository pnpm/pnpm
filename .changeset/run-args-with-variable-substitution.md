---
"pnpm": patch
---

On Windows, `pnpm run` now passes an argument such as `%OS:a=b%` to the script unchanged. `cmd` could replace it with the value of the variable.
