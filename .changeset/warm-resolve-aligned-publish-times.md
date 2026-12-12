---
"pnpm": patch
---

Sped up dependency resolution that reads packuments from a warm metadata cache. The on-disk mirror now stores publish times as an array aligned with the version list plus the completeness result, so a load skips parsing the per-version time object and re-running the completeness check https://github.com/pnpm/tasks/issues/328.
