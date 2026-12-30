---
"pnpm": patch
---

`pnpm setup` now updates the `env.nu` file that Nushell loads. It respects `XDG_CONFIG_HOME`, and on macOS it defaults to `~/Library/Application Support/nushell/env.nu` [#19399](https://github.com/pnpm/pnpm/issues/19399).
