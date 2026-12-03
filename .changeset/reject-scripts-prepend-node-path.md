---
"pnpm": major
---

pnpm fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS` when `pnpm-workspace.yaml` sets `scriptsPrependNodePath`. Earlier versions ignored the setting. Remove it from your configuration.
