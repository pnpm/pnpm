---
"pnpm": patch
---

Applying a patch whose hunk header names a line number too large for the platform now fails with "error applying hunk" and no longer crashes pnpm [#18963](https://github.com/pnpm/pnpm/issues/18963).
