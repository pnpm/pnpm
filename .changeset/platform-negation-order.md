---
"pnpm": patch
---

A `!value` entry in a package's `os`, `cpu`, or `libc` field now excludes that platform even when the same list also names it, as in `"os": ["linux", "!linux"]`. Such a package was installed on the platform it excludes [#18952](https://github.com/pnpm/pnpm/issues/18952).
