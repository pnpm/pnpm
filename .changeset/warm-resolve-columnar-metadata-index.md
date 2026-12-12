---
"pnpm": patch
---

Sped up dependency resolution that reads packuments from a warm metadata cache. The on-disk mirror now also stores a columnar index beside the JSON index, so a load bounds-checks fixed-width columns instead of parsing JSON https://github.com/pnpm/tasks/issues/328.
