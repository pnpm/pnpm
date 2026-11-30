---
"pnpm": patch
---

Filtered installs now apply catalog and override changes to registry dependencies of projects missing from disk. When removing an override requires a missing project's original dependency range, pnpm asks you to check out the project. A frozen install rejects a lockfile when a project records a dependency version that disagrees with its catalog entry [#18579](https://github.com/pnpm/pnpm/issues/18579).
