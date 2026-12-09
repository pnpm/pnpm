---
"pnpm": major
---

`pnpm setup` and `pnpm self-update` now install `pnpm`, `pn`, `pnpx`, and `pnx` as native shims, the same kind of shim a globally installed Node.js gets. On Windows they are `.exe` files, so a `^` in `--filter "@scope/app^..."` reaches pnpm unchanged in PowerShell and `cmd.exe` [discussion 16305](https://github.com/orgs/pnpm/discussions/16305).

On Linux and macOS, pnpm now runs the version a project pins in place of the current process, the way the `node` shim runs a pinned Node.js. The project's `pmOnFail` setting and the pin's `onFail` still decide whether pnpm switches.
