---
"pnpm": major
---

`useBetaCli`, `enablePnp`, `npmPath`, and `unsafePerm` are now reported as unrecognized settings. Lifecycle scripts always inherit pnpm's `TMPDIR`. Before, a script run as root got the package's `node_modules/.tmp` directory unless `unsafePerm` was `true`. The `--unsafe-perm` flag is still accepted and has no effect.
