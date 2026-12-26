---
"get-pnpm": patch
"pnpm": patch
---

`get-pnpm` now installs the version that the workspace root pins when a project is matched by a `packages` pattern with `.` or `..` segments or repeated slashes, such as `packages/./*`. It used to install the version that the project itself pins.
