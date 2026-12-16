---
"get-pnpm": patch
"pnpm": patch
---

When the pnpm package downloads its native binary on first run, the wrapper now reads the global `config.yaml` and `auth.ini` from `PNPM_CONFIG_HOME` when it is non-empty.
