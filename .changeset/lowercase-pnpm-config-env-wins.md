---
"pnpm": patch
---

When both `pnpm_config_<key>` and `PNPM_CONFIG_<KEY>` are set, pnpm now uses the lowercase variable. For settings where an empty value means unset, an empty variable in one spelling no longer hides a value set in the other spelling [#19002](https://github.com/pnpm/pnpm/issues/19002).
