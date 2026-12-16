---
"@pnpm/pnpr": patch
---

Publishing a package to pnpr uses less CPU. pnpr now decompresses each published tarball once. A registry that stores tars decompressed it three times, and other registries twice [#19056](https://github.com/pnpm/pnpm/issues/19056).
