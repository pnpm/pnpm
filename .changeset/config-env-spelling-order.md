---
"pnpm": patch
"get-pnpm": patch
---

If a setting is set as both `pnpm_config_<key>` and `PNPM_CONFIG_<KEY>`, pnpm now uses the variable that comes later in the environment, as npm does. The pnpm installer reads `npm_config_*` and `PNPM_CONFIG_*` variables the same way. An empty variable in one spelling no longer hides a value set in the other, except for settings where an empty value has a meaning [#19002](https://github.com/pnpm/pnpm/issues/19002).
