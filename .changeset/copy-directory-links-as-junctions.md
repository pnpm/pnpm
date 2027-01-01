---
"pnpm": patch
---

Fixed pnpm failing on Windows with "A required privilege is not held by the client" when it copied a directory that contains junctions or directory symlinks. This affected accounts without administrator rights or Developer Mode [#19550](https://github.com/pnpm/pnpm/issues/19550).
