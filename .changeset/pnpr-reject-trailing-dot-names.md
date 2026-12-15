---
"@pnpm/pnpr": patch
---

pnpr now rejects a hosted registry `namespace`, an artifact owner, and a pipeline run organization, workspace, or run ID that ends with `.`. Windows drops the trailing dot from a path, so `acme.` and `acme` would share one storage directory [#19016](https://github.com/pnpm/pnpm/issues/19016).
