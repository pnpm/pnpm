---
"pnpm": patch
---

An install that fails with `ERR_PNPM_PEER_DEP_ISSUES` under `strictPeerDependencies` no longer updates `pnpm-lock.yaml` or `node_modules`. Repeating the install, or running it with `--frozen-lockfile`, now fails too [#18727](https://github.com/pnpm/pnpm/issues/18727).
