---
"pnpm": patch
---

A `--filter` selector that selects both the dependents and the dependencies of a project, such as `...foo...`, no longer selects the dependencies of projects that only an earlier selector picked [#18960](https://github.com/pnpm/pnpm/issues/18960).
