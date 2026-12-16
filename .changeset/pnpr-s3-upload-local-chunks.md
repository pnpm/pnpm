---
"@pnpm/pnpr": patch
---

Container image pushes to a registry on S3 storage are faster. Completing an upload no longer downloads the chunks that the same replica received, and large layers upload to S3 in parallel parts [#19047](https://github.com/pnpm/pnpm/issues/19047).
