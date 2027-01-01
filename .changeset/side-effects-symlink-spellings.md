---
"pnpm": patch
---

pnpm now rebuilds a package if its cached build output has a symlink nested under another symlink whose path differs only in letter case or Unicode form. It also rebuilds the package if a cached path contains `.` or empty segments [#19540](https://github.com/pnpm/pnpm/issues/19540).
