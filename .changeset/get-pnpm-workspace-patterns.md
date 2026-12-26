---
"get-pnpm": patch
"pnpm": patch
---

`get-pnpm` now recognizes workspace projects when a `packages` pattern in `pnpm-workspace.yaml` contains `.` or `..` segments or repeated slashes, such as `packages/./*`. It used to install the version the project itself pins, even when the workspace root pinned another one.
