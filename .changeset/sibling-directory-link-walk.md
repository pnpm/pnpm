---
"pnpm": patch
---

Installing a local directory dependency now includes every file under a symlink that points to a sibling directory. pnpm used to drop the files of either the link or its target, depending on directory read order [#18961](https://github.com/pnpm/pnpm/issues/18961).
