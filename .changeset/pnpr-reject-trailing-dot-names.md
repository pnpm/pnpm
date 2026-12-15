---
"@pnpm/pnpr": patch
---

pnpr now rejects names that would share a storage directory on Windows or another case-insensitive filesystem. A hosted registry `namespace` or an artifact owner can no longer end with `.` or be a Windows device name such as `con`. The same rules apply to a pipeline run's organization and workspace, and a run ID can no longer be a device name. Two hosted registries of one ecosystem can no longer use namespaces that differ only in letter case. A config that uses such a name now fails to load, and pipeline runs recorded under such a name are no longer listed or served [#19016](https://github.com/pnpm/pnpm/issues/19016).
