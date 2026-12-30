---
"pnpm": patch
---

`pnpm setup` now updates the fish configuration when you run it from fish and `SHELL` names another shell. It also writes to `$XDG_CONFIG_HOME/fish/config.fish` when `XDG_CONFIG_HOME` is set [#19401](https://github.com/pnpm/pnpm/issues/19401).
