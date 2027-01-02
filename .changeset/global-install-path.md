---
"pnpm": minor
---

Global commands that install packages or runtimes, such as `pnpm add -g`, `pnpm install -g`, `pnpm runtime set -g`, and `pnpm env use -g`, now work when the global bin directory is not on `PATH` or when `PATH` is empty. pnpm installs the package or runtime and prints a warning that names the global bin directory to add to `PATH`.

Set `PNPM_AUTO_SETUP=1` to have pnpm run `pnpm setup` automatically when the global bin directory is the pnpm home bin directory. Automatic setup is skipped with a warning for a custom global bin directory.
