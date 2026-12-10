---
"pnpm": patch
---

`catalog.unused` is now read from the `PNPM_CONFIG_CATALOG_UNUSED` environment variable (`prune` or `ignore`) and `--config.catalog-unused`, like the other settings. Before, setting it that way was silently ignored.
