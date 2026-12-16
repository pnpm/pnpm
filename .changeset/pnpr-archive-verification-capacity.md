---
"@pnpm/pnpr": patch
---

pnpr now remembers that tens of thousands of hosted archives passed their integrity check, so large catalogs no longer download and hash the same archives again. pnpr also runs one archive integrity check per CPU core, and at least four at a time [#19053](https://github.com/pnpm/pnpm/issues/19053).
