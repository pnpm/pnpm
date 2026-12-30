---
"pnpm": major
---

`useBetaCli`, `enablePnp`, `npmPath`, and `unsafePerm` are now reported as unrecognized settings. pnpm no longer sets `TMPDIR` for lifecycle scripts. Before, with `unsafePerm: false`, the default when running as root, most lifecycle scripts got the package's `node_modules/.tmp` directory. Remove `--unsafe-perm` and `--no-unsafe-perm` from install commands.
