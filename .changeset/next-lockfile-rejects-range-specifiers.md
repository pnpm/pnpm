---
"pnpm": patch
---

pnpm now rejects a lockfile in the experimental next format when a project dependency or a catalog entry is written as a range or a dist-tag without a version. It reports that the version does not follow from the specifier [#19020](https://github.com/pnpm/pnpm/issues/19020).
