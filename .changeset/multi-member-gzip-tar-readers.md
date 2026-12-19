---
"pnpm": patch
---

Tar.gz release assets and fetched tarballs split across multiple gzip members are now listed and scanned in full. The readers stopped after the first gzip member, so `pnpm pack` reports and tool asset listing could miss files in the rest of a valid stream [#19258](https://github.com/pnpm/pnpm/issues/19258).
