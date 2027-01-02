---
"pnpm": patch
---

`pnpm install -g` and `pnpm add -g` now install the package even when the global bin directory is not on `PATH`, and print a warning with the directory to add to `PATH`. Set `PNPM_AUTO_SETUP=1` to run `pnpm setup` automatically.
