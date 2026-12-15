---
"@pnpm/pnpr": patch
---

A hosted registry with `tarballs: tar` now serves the revision-0 tarball of a published version at `<name>@<version>+r0`. It answered 404 before [#18975](https://github.com/pnpm/pnpm/issues/18975).
