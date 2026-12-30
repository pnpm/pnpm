---
"pnpm": patch
---

`minimumReleaseAgeExclude` entries approved during an install now go to the workspace's `pnpm-workspace.yaml`. A workspace with `sharedWorkspaceLockfile: false` or a separate `lockfileDir` wrote them to a new `pnpm-workspace.yaml` next to the member's lockfile.
