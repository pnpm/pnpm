---
"pnpm": patch
---

Filtered installs now apply catalog and override changes to registry dependencies of projects missing from disk. If a changed or removed override could have written a missing project's dependency range and pnpm cannot apply the new settings, it asks you to check out that project. A frozen install rejects a lockfile when a project records a dependency version that disagrees with its catalog entry [#18579](https://github.com/pnpm/pnpm/issues/18579).
