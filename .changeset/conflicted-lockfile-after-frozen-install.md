---
"pnpm": patch
---

Fixed `pnpm install` printing "Already up to date" and leaving Git conflict markers in `pnpm-lock.yaml` after `pnpm install --frozen-lockfile` ran on the conflicted file. It now writes the merged lockfile.
