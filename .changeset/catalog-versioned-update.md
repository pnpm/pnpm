---
"pnpm": patch
---

Fixed `pnpm update <name>@<version>` replacing a catalog reference in `package.json` in manual catalog mode. The update now moves the referenced catalog entry to the requested version or range [#18547](https://github.com/pnpm/pnpm/issues/18547).
