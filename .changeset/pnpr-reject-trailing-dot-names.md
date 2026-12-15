---
"@pnpm/pnpr": patch
---

pnpr now rejects names that Windows or another case-insensitive filesystem cannot store as distinct directories. A hosted registry `namespace` or an artifact owner can no longer end with `.`, contain a character Windows forbids in file names, or be a Windows device name such as `con`. The same rules apply to a pipeline run's organization and workspace, and a run ID can no longer be a device name. Two hosted registries of one ecosystem can no longer use namespaces that differ only in letter case. A config that uses such a name now fails to load, and pipeline runs recorded under such a name are no longer listed or served [#19016](https://github.com/pnpm/pnpm/issues/19016).
