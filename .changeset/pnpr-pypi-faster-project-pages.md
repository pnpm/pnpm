---
"@pnpm/pnpr": patch
---

Sped up Python Simple API project pages. A JSON page for a hosted project with 4,000 files now renders in about a third of the time. Repeat reads of a hosted package no longer scan its file or version rows in the metadata database [#19049](https://github.com/pnpm/pnpm/issues/19049).
