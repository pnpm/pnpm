---
"get-pnpm": patch
"pnpm": patch
---

The pnpm wrapper and `get-pnpm` now read the global `config.yaml` and `auth.ini` from `PNPM_CONFIG_HOME` when it is set.
