---
"pnpm": patch
---

A project that starts using a `catalog:` entry now resolves it to the version the lockfile already records for that catalog entry, as long as the entry's range has not changed. Before, it could get a newer version that another package had locked in the entry's range, and `pnpm install --frozen-lockfile` then rejected the lockfile. A plain `pnpm install` now repairs a lockfile in which projects disagree on a catalog entry's version [#18764](https://github.com/pnpm/pnpm/issues/18764).
