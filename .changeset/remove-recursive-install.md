---
"pnpm": major
---

pnpm no longer reads the `recursiveInstall` setting. A `pnpm-workspace.yaml` that sets it gets the unrecognized-setting warning. If the running pnpm satisfies the project's `packageManager` pin, the command fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. Pass `--filter "{.}..."` to select the current project and its workspace dependencies, or `--no-recursive` to select only the current project.
