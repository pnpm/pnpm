---
"@pnpm/pnpr": patch
---

The Maven repository now rejects a snapshot `maven-metadata.xml` upload whose `<lastUpdated>` is not a `yyyyMMddHHmmss` timestamp. MySQL refused or truncated such a value, while SQLite and PostgreSQL stored it [#19018](https://github.com/pnpm/pnpm/issues/19018).
