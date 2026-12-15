---
"pnpm": patch
---

`pnpm version` now quotes a project directory or intent id named `Null`, `NULL`, `True`, `TRUE`, `False`, or `FALSE` when it writes `.changeset/ledger.yaml`. Before, a name such as `Null` or `NULL` was written unquoted and the next command failed to read the ledger [#18994](https://github.com/pnpm/pnpm/issues/18994).
