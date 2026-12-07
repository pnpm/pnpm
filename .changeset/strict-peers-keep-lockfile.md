---
"pnpm": patch
---

An install that fails with `ERR_PNPM_PEER_DEP_ISSUES` under `strictPeerDependencies` no longer saves `pnpm-lock.yaml`. Repeating the install fails again. An install with `--frozen-lockfile` fails because the lockfile no longer matches `package.json` [#18727](https://github.com/pnpm/pnpm/issues/18727).
