---
"@pnpm/pnpr": patch
---

pnpr now matches package versions against an OSV record's `last_known_affected_version_range`. A record that lists only this range is no longer ignored [#18977](https://github.com/pnpm/pnpm/issues/18977).
