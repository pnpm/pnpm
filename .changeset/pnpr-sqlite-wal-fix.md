---
"@pnpm/pnpr": patch
---

pnpr's local SQLite databases now run SQLite 3.54.1, which fixes CVE-2026-119375. The libSQL backend gets the same fix. The bug let a database opened with a `-wal` file of a different page size return uninitialized memory.
