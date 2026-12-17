---
"pnpm": patch
---

Sped up installs that verify an existing lockfile. Hashing the pruned `time` section no longer builds a full JSON tree of the lockfile https://github.com/pnpm/tasks/issues/329.
