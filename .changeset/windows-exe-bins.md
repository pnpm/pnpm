---
"pnpm": minor
---

On Windows, `pnpm install` now adds `<command>.exe` to `node_modules/.bin` for a command whose file is an `.exe`, beside its `.cmd` shim. Cargo can run such a command as a subcommand, and rustc can use it as a linker or a wrapper.
