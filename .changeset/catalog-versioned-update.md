---
"pnpm": patch
---

Fixed `pnpm update <name>@<version>` replacing a catalog reference in `package.json` in manual catalog mode. The update now moves the referenced catalog entry and preserves its range operator [#18547](https://github.com/pnpm/pnpm/issues/18547).
