---
"pnpm": major
---

pnpm no longer recognizes the `scriptsPrependNodePath` setting. If the running pnpm satisfies the project's `packageManager` pin, a `pnpm-workspace.yaml` that sets it fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. Otherwise pnpm warns about it. Remove the setting from your configuration.
