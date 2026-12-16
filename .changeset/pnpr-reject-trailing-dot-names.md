---
"@pnpm/pnpr": patch
---

pnpr now rejects names that Windows would not store as distinct directories. A hosted registry `namespace`, or a pipeline run's organization or workspace, can no longer end with `.`. These names, and pipeline run IDs, can no longer be a Windows device name such as `con`. A config that uses such a name now fails to load, and pipeline runs recorded under such a name are no longer listed or served [#19016](https://github.com/pnpm/pnpm/issues/19016).
