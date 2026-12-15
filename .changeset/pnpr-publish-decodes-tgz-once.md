---
"@pnpm/pnpr": patch
---

pnpr now decompresses a published tarball once. A registry that stores tars decompressed it three times per publish, and other registries twice [#19056](https://github.com/pnpm/pnpm/issues/19056).
