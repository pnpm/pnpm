---
"@pnpm/pnpr": patch
---

pnpr now remembers that tens of thousands of hosted archives passed their integrity check, so large catalogs no longer download and hash the same archives again. Archive integrity checks now run on every available CPU core [#19053](https://github.com/pnpm/pnpm/issues/19053).
