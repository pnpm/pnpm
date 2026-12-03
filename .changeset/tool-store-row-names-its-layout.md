---
"pnpm": patch
---

Fixed a tool staying broken after the format of its download was corrected. When pnpm had stored a download as a program on its own, and the lockfile later unpacked the same download as an archive, pnpm kept linking the stored download as the command.
