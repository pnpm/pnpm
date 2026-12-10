---
"pnpm": patch
---

`catalogPrune` and `cleanupUnusedCatalogs` are now read from `pnpm_config_*` environment variables and `--config.*`, like the other prune settings. Before, setting them that way was silently ignored.
