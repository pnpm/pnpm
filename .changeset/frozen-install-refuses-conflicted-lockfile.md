---
"pnpm": minor
---

`pnpm install --frozen-lockfile` and `pnpm ci` now fail with `ERR_PNPM_LOCKFILE_MERGE_CONFLICT` if `pnpm-lock.yaml` has Git conflict markers. This includes installs in CI, where the lockfile is frozen by default. Run `pnpm install --no-frozen-lockfile` to merge the conflicts.

Fixed `pnpm install` printing "Already up to date" and leaving the conflict markers in place after an earlier frozen install had accepted them.
