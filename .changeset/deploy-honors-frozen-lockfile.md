---
"pnpm": patch
---

`pnpm deploy --frozen-lockfile` now fails with `ERR_PNPM_OUTDATED_LOCKFILE` when the lockfile is not in sync with the `package.json` of the deployed project or of a workspace project deployed with it. It fails with `ERR_PNPM_NO_LOCKFILE` when the lockfile the projects need is missing. The `frozenLockfile` setting has the same effect. Previously the deploy ignored both and succeeded [#19214](https://github.com/pnpm/pnpm/issues/19214).
