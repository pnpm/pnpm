---
"@pnpm/pnpr": patch
---

pnpr now decompresses each published tarball once while checking it. For a registry that stores `.tgz` files, checking a 38 MB tarball takes about 20% less time [#19056](https://github.com/pnpm/pnpm/issues/19056).
