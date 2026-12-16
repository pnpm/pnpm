---
"@pnpm/pnpr": patch
---

Pushing an OCI manifest or index that references thousands of blobs is faster. pnpr now checks each referenced blob once [#19060](https://github.com/pnpm/pnpm/issues/19060).
