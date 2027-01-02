---
"pnpm": patch
---

`pnpm install -g`, `pnpm add -g`, `pnpm runtime set -g`, and `pnpm env use -g` now install the runtime or package even when the global bin directory is not on `PATH`, and print a warning with the directory to add to `PATH`. Set `PNPM_AUTO_SETUP=1` to run `pnpm setup` automatically when the global bin directory is the pnpm home bin directory.
